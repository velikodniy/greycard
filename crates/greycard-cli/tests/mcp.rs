//! The protocol as a local vision host sees it: one process, many independent calls.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use base64::prelude::*;
use greycard_edit::{Edit, Placement, Preset, Section, Sidecar};
use greycard_engine::testing::{linear_dng, monochrome_dng};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(60);

struct Host {
    child: Child,
    lines: Receiver<String>,
    id: u32,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Host {
    fn command(home: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_greycard"));
        command
            .args(["-vv", "mcp"])
            .current_dir(home)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("RUST_LOG")
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(home.join("stderr")).unwrap());
        command
    }

    fn start(home: &Path) -> Self {
        Self::connect(home, usize::MAX, drop)
    }

    fn connect(
        home: &Path,
        read_replies: usize,
        then: impl FnOnce(ChildStdout) + Send + 'static,
    ) -> Self {
        let mut child = Self::command(home).spawn().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(&mut stdout).lines().take(read_replies) {
                if send.send(line.unwrap()).is_err() {
                    break;
                }
            }
            then(stdout);
        });
        let mut host = Self {
            child,
            lines,
            id: 0,
        };
        let init = host.request(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name":"vision-test", "version":"1"}
            }),
        );
        assert_eq!(init["protocolVersion"], "2025-11-25");
        assert_eq!(init["serverInfo"]["name"], "greycard");
        assert_eq!(init["capabilities"], json!({"tools":{}, "prompts":{}}));
        let instructions = init["instructions"].as_str().unwrap();
        for tool in ["preview_photo", "list_presets", "export_photo"] {
            assert!(instructions.contains(tool), "missing guidance for {tool}");
        }
        host.send(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}));
        host
    }

    fn send(&mut self, message: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    fn reply(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0", "id":self.id, "method":method, "params":params}));
        let line = self.lines.recv_timeout(TIMEOUT).expect("MCP response");
        let reply: Value =
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("stdout: {line}: {e}"));
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], self.id);
        reply
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let mut reply = self.reply(method, params);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].take()
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name":name, "arguments":args}))
    }

    fn success(&mut self, name: &str, args: Value) -> Value {
        let result = self.call(name, args);
        assert_eq!(result["isError"], false, "{result}");
        let text = &result["content"][0];
        assert_eq!(text["type"], "text");
        let summary: Value = serde_json::from_str(text["text"].as_str().unwrap()).unwrap();
        assert_eq!(summary, result["structuredContent"]);
        assert_eq!(
            result["content"].as_array().unwrap().len(),
            if name == "preview_photo" { 2 } else { 1 }
        );
        result
    }

    fn preview(&mut self, args: Value) -> (Value, RgbImage) {
        let mut result = self.success("preview_photo", args);
        let summary = result["structuredContent"].take();
        let image = &result["content"][1];
        assert_eq!(image["type"], "image");
        assert_eq!(image["mimeType"], "image/jpeg");
        let data = image["data"].as_str().unwrap();
        assert!(!summary.to_string().contains(data));
        let bytes = BASE64_STANDARD.decode(data).unwrap();
        let pixels = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .unwrap()
            .into_rgb8();
        assert_eq!(summary["width"], pixels.width());
        assert_eq!(summary["height"], pixels.height());
        assert!(summary.get("output").is_none());
        (summary, pixels)
    }

    fn refused(&mut self, name: &str, args: Value, why: &str) {
        let result = self.call(name, args);
        assert_eq!(result["isError"], true, "expected {why}: {result}");
        assert!(result.get("structuredContent").is_none());
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0]["type"], "text");
        assert!(
            content[0]["text"].as_str().unwrap().contains(why),
            "expected {why}: {result}"
        );
    }

    fn wait_for_exit(&mut self) -> std::process::ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(start.elapsed() < TIMEOUT, "server did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn close(mut self) {
        drop(self.child.stdin.take());
        let status = self.wait_for_exit();
        assert!(status.success(), "{status}");
        assert_eq!(
            self.lines.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}

#[test]
fn a_broken_response_pipe_fails_even_while_stdin_is_open() {
    let home = tempfile::tempdir().unwrap();
    let mut host = Host::connect(home.path(), 1, drop);
    // The reader exits after the initialize reply, closing the only read end.
    assert_eq!(
        host.lines.recv_timeout(TIMEOUT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    host.send(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
    assert_eq!(host.wait_for_exit().code(), Some(1));
    let stderr = fs::read_to_string(home.path().join("stderr")).unwrap();
    assert!(
        stderr.contains("Error: MCP") && stderr.contains("stdout"),
        "{stderr}"
    );
}

#[test]
fn closing_stdin_while_a_preview_is_blocked_on_stdout_exits() {
    let home = tempfile::tempdir().unwrap();
    // Fine, irregular detail keeps the JPEG larger than the stdout pipe.
    let mut seed = 1_u32;
    RgbImage::from_fn(768, 512, |_, _| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let [_, r, g, b] = seed.to_le_bytes();
        Rgb([r, g, b])
    })
    .save(home.path().join("noise.png"))
    .unwrap();
    let (started, unread) = mpsc::channel();
    let mut host = Host::connect(home.path(), 1, move |mut stdout| {
        // Wait for real backpressure, not merely for the request to be queued.
        stdout.read_exact(&mut [0; 4096]).unwrap();
        started.send(stdout).unwrap();
    });
    host.send(json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"name":"preview_photo","arguments":{"path":"noise.png"}}}));
    let _open_pipe = unread.recv_timeout(TIMEOUT).expect("preview started");
    host.close();
}

#[cfg(unix)]
#[test]
fn a_read_error_is_not_a_clean_eof() {
    let home = tempfile::tempdir().unwrap();
    // A directory is a valid descriptor but read(2) fails with EISDIR.
    let child = Host::command(home.path())
        .stdin(fs::File::open(home.path()).unwrap())
        .spawn()
        .unwrap();
    let mut host = Host {
        child,
        lines: mpsc::channel().1,
        id: 0,
    };
    assert_eq!(host.wait_for_exit().code(), Some(1));
    let stderr = fs::read_to_string(home.path().join("stderr")).unwrap();
    assert!(stderr.contains("Error: MCP reading stdin"), "{stderr}");
}

// Red and green on top, blue and grey below. Fine stripes make detail changes visible.
fn picture(path: &Path, width: u32, height: u32) {
    RgbImage::from_fn(width, height, |x, y| {
        let rgb = match (x < width / 2, y < height / 2) {
            (true, true) => [145, 45, 35],
            (false, true) => [40, 140, 35],
            (true, false) => [30, 55, 150],
            (false, false) => [85, 85, 85],
        };
        Rgb(rgb.map(|c| c + (x % 8) as u8 * 3))
    })
    .save(path)
    .unwrap();
}

#[test]
fn prompts_return_user_requests_without_opening_a_photo() {
    let home = tempfile::tempdir().unwrap();
    let mut host = Host::start(home.path());
    let list = host.request("prompts/list", json!({}));
    let prompts = list["prompts"].as_array().unwrap();
    let path = r#"Pictures\Soirée "bleue".dng"#;
    let mut tasks = Vec::new();
    for name in ["edit_photo", "compare_edits"] {
        let prompt = prompts.iter().find(|p| p["name"] == name).unwrap();
        let args = prompt["arguments"].as_array().unwrap();
        let required = |key: &str| {
            args.iter().find(|a| a["name"] == key).unwrap()["required"]
                .as_bool()
                .unwrap_or(false)
        };
        assert!(required("path"));
        assert!(!required("goal"));
        for brief in [
            json!({"path":path}),
            json!({"path":path,"goal":"Keep the blue hour."}),
        ] {
            let result = host.request("prompts/get", json!({"name":name,"arguments":brief}));
            let [message] = result["messages"].as_array().unwrap().as_slice() else {
                panic!("expected one request: {result}");
            };
            assert_eq!(message["role"], "user");
            assert_eq!(message["content"]["type"], "text");
            let text = message["content"]["text"].as_str().unwrap();
            let (task, data) = text.rsplit_once('\n').unwrap();
            assert_eq!(serde_json::from_str::<Value>(data).unwrap(), brief);
            assert!(task.contains("preview_photo"));
            assert!(!task.contains(path));
            if brief.get("goal").is_none() {
                tasks.push(task.to_owned());
            }
        }
    }
    assert_ne!(tasks[0], tasks[1]);
    host.close();
}

#[test]
fn bad_prompt_arguments_are_protocol_errors_and_leave_the_host_connected() {
    let home = tempfile::tempdir().unwrap();
    let mut host = Host::start(home.path());
    for params in [
        json!({"name":"unknown","arguments":{"path":"frame.dng"}}),
        json!({"name":"edit_photo"}),
        json!({"name":"edit_photo","arguments":{"path":"  "}}),
        json!({"name":"edit_photo","arguments":{"path":"frame\n.dng"}}),
        json!({"name":"compare_edits","arguments":{"path":"frame.dng","goal":"a\u{2028}b"}}),
        json!({"name":"compare_edits","arguments":{"path":"frame.dng","goal":5}}),
        json!({"name":"compare_edits","arguments":{"path":"frame.dng","output":"new.jpg"}}),
    ] {
        let reply = host.reply("prompts/get", params);
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
        assert!(reply.get("result").is_none());
    }
    let presets = host.success("list_presets", json!({}));
    assert_eq!(presets["structuredContent"]["presets"], json!([]));
    host.close();
}

#[test]
fn a_vision_host_sees_each_recipe_from_the_same_start() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("card.png");
    picture(&path, 1152, 576);
    let mut host = Host::start(home.path());
    let list = host.request("tools/list", json!({}));
    let tools: BTreeMap<_, _> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["name"].as_str().unwrap(), t))
        .collect();
    assert_eq!(
        tools.keys().copied().collect::<Vec<_>>(),
        ["export_photo", "list_presets", "preview_photo"]
    );
    for (name, tool) in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], name != "export_photo");
        if name == "export_photo" {
            assert_eq!(tool["annotations"]["destructiveHint"], false);
        }
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    let presets = host.success("list_presets", json!({}));
    assert_eq!(presets["structuredContent"], json!({"presets":[]}));
    let (base, before) = host.preview(json!({"path":"card.png"}));
    assert_eq!(base["kind"], "picture");
    assert_eq!(base["base"], "default");
    assert!(base["controls"].get("display_curve").is_none());
    assert_eq!(before.dimensions(), (1024, 512));
    assert!(before.get_pixel(200, 100)[0] > 120);
    assert!(before.get_pixel(200, 400)[2] > 120);
    let (_, after) = host.preview(json!({"path":path,"edits":{"exposure":1.0}}));
    assert!(after.get_pixel(800, 400)[1] > before.get_pixel(800, 400)[1] + 20);
    let (_, again) = host.preview(json!({"path":path}));
    assert!(
        before == again,
        "a previous call changed the starting pixels"
    );
    host.close();
}

// Include the names of directories too: even an empty new sidecar folder is a write.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut contents = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            contents.extend(snapshot(&path));
            contents.insert(path, Vec::new());
        } else {
            let bytes = fs::read(&path).unwrap();
            contents.insert(path, bytes);
        }
    }
    contents
}

#[test]
fn a_raw_takes_the_xmp_turn_but_does_not_import_the_develop() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("shoot");
    fs::create_dir(&dir).unwrap();
    let raw = dir.join("frame.dng");
    linear_dng(&raw, 200, 120, "PrivateMake", "PrivateModel");
    fs::write(
        raw.with_extension("xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
          <rdf:Description rdf:about="" xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
            xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
            tiff:Orientation="6" crs:HasSettings="True" crs:Exposure2012="+2.00"/>
        </rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let before = snapshot(&dir);
    let mut host = Host::start(home.path());
    let (base, image) = host.preview(json!({"path":raw}));
    assert_eq!(base["kind"], "raw");
    assert_eq!(base["base"], "default");
    assert_eq!(base["controls"]["exposure"], 0.0);
    assert_eq!(image.dimensions(), (120, 200));
    assert!(image.get_pixel(60, 175)[1] > image.get_pixel(60, 20)[1]);
    assert!(!base.to_string().contains("PrivateModel"));
    assert!(base.get("offset_range").is_none());
    let white = json!({"mode":"custom","temperature":5200.0,"tint":0.002});
    let edits = json!({"white_balance":white, "display_curve":"agx", "straighten":5.0,
        "crop":{"x":0.1,"y":0.1,"w":0.8,"h":0.8}});
    let (adjusted, cropped) = host.preview(json!({"path":raw,"edits":edits}));
    assert_eq!(adjusted["controls"]["white_balance"], white);
    assert_eq!(adjusted["controls"]["display_curve"], "agx");
    assert!(cropped.width() < 96 && cropped.height() < 160);
    let out = home.path().join("out.jpg");
    host.success(
        "export_photo",
        json!({"path":raw,"edits":edits,"output":out}),
    );
    let bytes = fs::read(out).unwrap();
    for marker in ["Exif\0\0", "PrivateModel", "http://ns.adobe.com/xap/"] {
        assert!(
            !bytes.windows(marker.len()).any(|w| w == marker.as_bytes()),
            "{marker}"
        );
    }
    host.close();
    assert!(before == snapshot(&dir), "the raw or its sidecars changed");
}

#[test]
fn a_rating_alone_does_not_make_a_saved_edit() {
    let home = tempfile::tempdir().unwrap();
    let photo = home.path().join("rated.png");
    picture(&photo, 80, 60);
    let mut host = Host::start(home.path());
    let (_, original) = host.preview(json!({"path":photo}));
    let mut sidecar = Sidecar::starting_at(&Edit::for_picture());
    sidecar.meta.rating = 3;
    sidecar.save(&photo).unwrap();
    let (summary, rated) = host.preview(json!({"path":photo}));
    assert_eq!(summary["base"], "default");
    assert!(rated == original);
    let result = host.success("export_photo", json!({"path":photo,"output":"rated.jpg"}));
    assert_eq!(result["structuredContent"]["base"], "default");
    host.close();
}

#[cfg(unix)]
#[test]
fn a_failed_sidecar_lookup_is_not_a_missing_edit() {
    let home = tempfile::tempdir().unwrap();
    let photo = home.path().join("image.png");
    picture(&photo, 80, 60);
    // A loop makes the hidden placement inaccessible even when running as root.
    std::os::unix::fs::symlink(".greycard", home.path().join(".greycard")).unwrap();
    let mut host = Host::start(home.path());
    host.refused("preview_photo", json!({"path":photo}), "sidecar");
    host.refused(
        "export_photo",
        json!({"path":photo,"output":"new.jpg"}),
        "sidecar",
    );
    assert!(!home.path().join("new.jpg").exists());

    // A readable copy beside the photo still wins over a failed lookup.
    let mut sidecar = Sidecar::starting_at(&Edit::for_picture());
    let mut edit = sidecar.current().clone();
    edit.light.exposure = 0.75;
    assert!(sidecar.record(edit));
    fs::write(Sidecar::path_for(&photo), sidecar.to_json()).unwrap();
    let (summary, _) = host.preview(json!({"path":photo}));
    assert_eq!(summary["base"], "saved");
    assert_eq!(summary["controls"]["exposure"], 0.75);
    host.close();
}

#[test]
fn a_preset_then_absolute_controls_on_a_framed_picture() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("shoot");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("pair.jpg");
    picture(&path, 200, 120);
    linear_dng(&dir.join("pair.dng"), 240, 160, "Test", "Cam");
    let mut sidecar = Sidecar::starting_at(&Edit::for_picture());
    sidecar.turn_by(1, Some(200.0 / 120.0));
    let mut edit = sidecar.current().clone();
    edit.light.exposure = -0.5;
    edit.color.enabled = false;
    edit.geometry.crop = Some(greycard_edit::geometry::Crop::of([0.25, 0.125, 0.5, 0.75]));
    assert!(sidecar.record(edit.clone()));
    sidecar.save_unchecked(&path, Placement::Folder).unwrap();
    let folder = home.path().join("config/greycard/presets/Film");
    fs::create_dir_all(&folder).unwrap();
    let mut look = Edit::default();
    look.light.exposure = 1.0;
    look.light.tone.shadows = 0.5;
    look.display_curve = greycard_edit::DisplayCurve::Agx;
    look.detail.enabled = false;
    Preset::from_edit(
        "Daylight",
        &look,
        &[Section::Light, Section::DisplayCurve, Section::Detail],
    )
    .save_to(&folder.join("Day.gcp"))
    .unwrap();
    fs::write(folder.join("broken.gcp"), b"not a preset").unwrap();
    let before = snapshot(&dir);
    let mut host = Host::start(home.path());
    let list = host.success("list_presets", json!({}));
    assert_eq!(
        list["structuredContent"],
        json!({"presets":[{"key":"Film/Day.gcp","name":"Daylight"}]})
    );
    let (base, original) = host.preview(json!({"path":path}));
    assert_eq!(base["kind"], "picture");
    assert_eq!(base["base"], "saved");
    assert_eq!(base["controls"]["exposure"], -0.5);
    assert_eq!(original.dimensions(), (60, 150));
    assert!(original.get_pixel(10, 25)[2] > 90);
    assert!(original.get_pixel(50, 25)[0] > 90);
    assert!(original.get_pixel(50, 125)[1] > 90);
    assert!(base["offset_range"]["mired"][1].as_f64().unwrap() > 10.0);
    assert!(base["offset_range"]["tint"][0].as_f64().unwrap() < 0.0);
    let key = "Film/Day.gcp";
    host.refused(
        "preview_photo",
        json!({"path":path,"edits":{"preset":key,"texture":0.1}}),
        "detail_enabled",
    );
    host.refused(
        "preview_photo",
        json!({"path":path,"edits":{"vibrance":0.0}}),
        "color_enabled",
    );
    let white = json!({"mode":"offset","mired":10.0,"tint":0.0});
    let recipe = json!({"preset":key,"exposure":0,"shadows":null,"white_balance":white,
        "detail_enabled":true,"clarity":0.5,"color_enabled":false,
        "crop":{"x":0.5,"y":0,"w":0.5,"h":0.5}});
    let (summary, red) = host.preview(json!({"path":path,"edits":recipe}));
    let controls = &summary["controls"];
    assert_eq!(controls["exposure"], 0.0);
    assert_eq!(controls["shadows"], 0.5);
    assert_eq!(controls["color_enabled"], false);
    assert_eq!(controls["white_balance"], white);
    assert!(controls.get("preset").is_none() && controls.get("crop").is_none());
    assert!(summary["warnings"].to_string().contains("display-curve"));
    assert_eq!(red.dimensions(), (30, 75));
    assert!(red.get_pixel(15, 30)[0] > 120 && red.get_pixel(15, 30)[2] < 80);
    let (_, detailed) =
        host.preview(json!({"path":path,"edits":{"texture":1,"clarity":0.5,"structure":0.5}}));
    assert!(detailed != original, "detail sliders had no effect");
    let out = home.path().join("edited.png");
    host.success(
        "export_photo",
        json!({"path":path,"output":out,"edits":recipe}),
    );
    assert!(
        before == snapshot(&dir),
        "the picture, its history or its companion changed"
    );

    edit.light.exposure = 0.75;
    assert!(sidecar.record(edit));
    sidecar.save_unchecked(&path, Placement::Folder).unwrap();
    let changed = snapshot(&dir);
    let (reread, brighter) = host.preview(json!({"path":path}));
    assert_eq!(reread["controls"]["exposure"], 0.75);
    assert!(brighter.get_pixel(10, 25)[2] > original.get_pixel(10, 25)[2]);
    host.close();
    assert!(changed == snapshot(&dir));
}

#[test]
fn only_unsupported_shapes_in_the_effective_masks_are_reported() {
    use greycard_edit::mask::{Component, LandscapeGroup, Shape};

    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("garden.png");
    picture(&path, 80, 60);
    let mask = |id, name: &str, enabled, active| greycard_edit::Adjustment {
        id,
        name: name.into(),
        enabled,
        mask: greycard_edit::Mask {
            components: vec![Component {
                enabled: active,
                shape: Shape::Landscape {
                    group: LandscapeGroup::Other("grass".into()),
                },
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut sidecar = Sidecar::starting_at(&Edit::for_picture());
    let mut edit = sidecar.current().clone();
    edit.adjustments = vec![
        mask(1, "Lawn", true, true),
        mask(2, "Disabled adjustment", false, true),
        mask(3, "Disabled shape", true, false),
    ];
    assert!(sidecar.record(edit.clone()));
    sidecar.save(&path).unwrap();
    edit.adjustments = vec![mask(4, "Meadow", true, true)];
    let presets = home.path().join("config/greycard/presets");
    fs::create_dir_all(&presets).unwrap();
    Preset::from_edit("Meadow", &edit, &[Section::Adjustments])
        .save_to(&presets.join("Meadow.gcp"))
        .unwrap();

    let mut host = Host::start(home.path());
    for (name, edits) in [
        ("Lawn", json!({})),
        ("Meadow", json!({"preset":"Meadow.gcp"})),
    ] {
        let (preview, _) = host.preview(json!({"path":path,"edits":edits}));
        let output = format!("{name}.jpg");
        let export = host.success(
            "export_photo",
            json!({"path":path,"edits":edits,"output":output}),
        );
        for summary in [&preview, &export["structuredContent"]] {
            let warnings = summary["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            let warning = warnings[0].as_str().unwrap();
            assert!(
                warning.contains(name) && warning.contains("unsupported"),
                "{warning}"
            );
        }
    }
    host.close();
}

#[test]
fn missing_local_models_are_reported_on_both_paths() {
    let home = tempfile::tempdir().unwrap();
    let store = greycard_ai::Store::at(home.path().join("cache/greycard/models"));
    let folder = store.dir(&greycard_ai::DEPTH);
    fs::create_dir_all(&folder).unwrap();
    let part = folder.join("unfinished.onnx.part");
    fs::File::create(&part)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    let cache = snapshot(store.root());
    let dir = home.path().join("shoot");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("masked.dng");
    linear_dng(&path, 180, 120, "Test", "Cam");
    let mut sidecar = Sidecar::default();
    let mut edit = sidecar.current().clone();
    edit.adjustments.push(greycard_edit::Adjustment {
        name: "Person".into(),
        mask: greycard_edit::Mask {
            components: vec![greycard_edit::mask::Component {
                shape: greycard_edit::mask::Shape::Subject {},
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(sidecar.record(edit));
    sidecar.save(&path).unwrap();
    let scan = dir.join("masked.png");
    picture(&scan, 180, 120);
    sidecar.save(&scan).unwrap();
    let presets = home.path().join("config/greycard/presets");
    fs::create_dir_all(&presets).unwrap();
    Preset::from_edit("Raw", &Edit::default(), &[Section::DisplayCurve])
        .save_to(&presets.join("Raw.gcp"))
        .unwrap();
    let before = snapshot(&dir);
    let mut host = Host::start(home.path());
    let (preview, _) = host.preview(json!({"path":path}));
    let export = host.success("export_photo", json!({"path":path,"output":"masked.jpg"}));
    for summary in [&preview, &export["structuredContent"]] {
        assert_eq!(summary["base"], "saved");
        assert!(
            summary["warnings"]
                .to_string()
                .contains("Person's Subject shape"),
            "{summary}"
        );
    }
    // A preset warning and an omission from the develop must both survive.
    let edits = json!({"preset":"Raw.gcp"});
    let (preview, _) = host.preview(json!({"path":scan,"edits":edits}));
    let export = host.success(
        "export_photo",
        json!({"path":scan,"edits":edits,"output":"scan.jpg"}),
    );
    for summary in [&preview, &export["structuredContent"]] {
        let warnings = summary["warnings"].as_array().unwrap();
        for missing in ["display-curve", "Person's Subject shape"] {
            assert!(
                warnings
                    .iter()
                    .any(|s| s.as_str().unwrap().contains(missing)),
                "{summary}"
            );
        }
    }
    host.close();
    assert!(before == snapshot(&dir));
    assert_eq!(snapshot(store.root()), cache, "MCP swept the model store");
}

#[test]
fn exports_replay_the_preview_and_never_replace_an_entry() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let source = dir.join("source.png");
    picture(&source, 240, 160);
    let original = fs::read(&source).unwrap();
    let mut host = Host::start(dir);
    let edits = json!({"exposure":0.6,"highlights":-0.4,"clarity":0.15});
    let (_, preview) = host.preview(json!({"path":source,"edits":edits,"long_edge":120}));
    assert_eq!(preview.dimensions(), (120, 80));
    let args = json!({"path":source,"edits":edits,"output":"result.jpeg","long_edge":120});
    let export = host.success("export_photo", args.clone());
    let summary = &export["structuredContent"];
    assert_eq!(summary["output"], "result.jpeg");
    assert_eq!(summary["format"], "JPEG");
    let jpeg = dir.join("result.jpeg");
    let saved = fs::read(&jpeg).unwrap();
    assert!(image::open(&jpeg).unwrap().into_rgb8() == preview);
    host.refused("export_photo", args, "output already exists: result.jpeg");
    assert_eq!(fs::read(jpeg).unwrap(), saved);

    for (name, edge, size, format) in [
        ("out.png", None, (240, 160), image::ImageFormat::Png),
        (
            "out.tiff",
            Some(u32::MAX),
            (240, 160),
            image::ImageFormat::Tiff,
        ),
        ("out.webp", Some(60), (60, 40), image::ImageFormat::WebP),
    ] {
        let path = dir.join(name);
        let reply = host.success(
            "export_photo",
            json!({"path":source,"output":path,"long_edge":edge}),
        );
        let summary = &reply["structuredContent"];
        assert_eq!(summary["width"], size.0);
        assert_eq!(summary["height"], size.1);
        let bytes = fs::read(path).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), format);
        if format != image::ImageFormat::WebP {
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), size);
            if format == image::ImageFormat::Tiff {
                assert_eq!(decoded.color(), image::ColorType::Rgb16);
            }
        }
    }

    fs::hard_link(&source, dir.join("hard.png")).unwrap();
    let aliases = ["source.png", "./source.png", "hard.png"];
    #[cfg(unix)]
    for (name, target) in [("link.png", "source.png"), ("dangling.png", "absent.png")] {
        std::os::unix::fs::symlink(target, dir.join(name)).unwrap();
        host.refused(
            "export_photo",
            json!({"path":source,"output":name}),
            "output already exists:",
        );
    }
    for name in aliases {
        host.refused(
            "export_photo",
            json!({"path":source,"output":name}),
            "output already exists:",
        );
    }
    assert!(!dir.join("absent.png").exists());
    assert_eq!(fs::read(source).unwrap(), original);
    host.close();
}

#[test]
fn invalid_calls_leave_no_output_and_the_next_preview_still_works() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    picture(&dir.join("good.png"), 64, 40);
    picture(&dir.join("bad.png"), 64, 40);
    fs::write(dir.join("bad.png.gcd"), b"not a sidecar").unwrap();
    fs::write(dir.join("broken.jpg"), b"not a picture").unwrap();
    fs::write(dir.join("other.xyz"), b"not a frame").unwrap();
    fs::write(
        dir.join("hdr.heic"),
        greycard_core::testing::heif::head(Some((9, 16, 9))),
    )
    .unwrap();
    linear_dng(&dir.join("color.dng"), 160, 100, "Test", "Cam");
    monochrome_dng(&dir.join("mono.dng"), 160, 100);
    let external = dir.join("outside.gcp");
    Preset::from_edit("Outside", &Edit::default(), &[Section::Light])
        .save_to(&external)
        .unwrap();
    let mut host = Host::start(dir);
    host.preview(json!({"path":"good.png"}));
    host.refused("list_presets", json!({"dir":"."}), "dir");
    host.refused(
        "preview_photo",
        json!({"path":"good.png","output":"new.jpg"}),
        "output",
    );
    for edge in [15, 1601] {
        host.refused(
            "preview_photo",
            json!({"path":"good.png","long_edge":edge}),
            "long_edge",
        );
    }
    for (path, why) in [
        ("", "path"),
        (".", "regular file"),
        ("broken.jpg", "decoding"),
        ("bad.png", "sidecar"),
        ("other.xyz", "unsupported"),
        ("missing.png", "path"),
        ("hdr.heic", "unsupported"),
    ] {
        host.refused("export_photo", json!({"path":path,"output":"new.jpg"}), why);
    }
    for (edits, why) in [
        // Even a complete positional sequence of all 21 fields is not a recipe.
        (json!(vec![Value::Null; 21]), "object"),
        (json!({"crop":[0,0,0.5,1]}), "object"),
        (json!({"white_balance":["as_shot"]}), "object"),
        (json!({"display_curve":{"agx":null}}), "display_curve"),
    ] {
        host.refused(
            "preview_photo",
            json!({"path":"color.dng","edits":edits}),
            why,
        );
        host.refused(
            "export_photo",
            json!({"path":"color.dng","output":"new.jpg","edits":edits}),
            why,
        );
    }
    let (plain, _) = host.preview(json!({"path":"color.dng","edits":null}));
    let (no_op, _) = host.preview(json!({"path":"color.dng",
        "edits":{"crop":null,"white_balance":null,"display_curve":null}}));
    assert_eq!(plain, no_op);
    for (edits, why) in [
        (
            json!({"preset":"absent"}),
            "unknown preset key: absent; call list_presets",
        ),
        (json!({"preset":external}), "unknown preset key"),
        (json!({"preset":""}), "nonempty"),
        (json!({"typo":1}), "typo"),
        (json!({"exposure":5.0000001}), "exposure"),
        (json!({"contrast":0.49}), "contrast"),
        (json!({"highlights":2.1}), "highlights"),
        (json!({"midtones":-3}), "midtones"),
        (json!({"shadows":3}), "shadows"),
        (json!({"whites":-2.1}), "whites"),
        (json!({"blacks":0.31}), "blacks"),
        (json!({"saturation":-1.1}), "saturation"),
        (json!({"vibrance":1.1}), "vibrance"),
        (json!({"texture":2}), "texture"),
        (json!({"clarity":-2}), "clarity"),
        (json!({"structure":1.1}), "structure"),
        (json!({"dehaze":1.1}), "dehaze"),
        (json!({"light_enabled":false,"exposure":0}), "light_enabled"),
        (json!({"display_curve":"channels"}), "display_curve"),
        (
            json!({"white_balance":{"mode":"custom","temperature":5000,"tint":0}}),
            "color raw",
        ),
        (json!({"white_balance":{"mode":"as_shot","tint":0}}), "tint"),
        (json!({"white_balance":{"mode":"offset","mired":1}}), "tint"),
        (
            json!({"white_balance":{"mode":"offset","mired":800,"tint":0}}),
            "mired",
        ),
        (
            json!({"white_balance":{"mode":"offset","mired":0,"tint":1}}),
            "tint",
        ),
        (json!({"straighten":-46}), "straighten"),
        (json!({"crop":{"x":0,"y":0,"w":1,"h":1,"extra":0}}), "extra"),
        (json!({"crop":{"x":-0.1,"y":0,"w":1,"h":1}}), "crop"),
        (json!({"crop":{"x":0.5,"y":0,"w":0.6,"h":1}}), "crop"),
        (json!({"crop":{"x":0,"y":0.2,"w":0.9,"h":0.9}}), "crop"),
        (json!({"crop":{"x":0,"y":0,"w":0.01,"h":1}}), "crop"),
        (json!({"crop":{"x":0,"y":0,"w":1,"h":0.02}}), "pixel"),
    ] {
        host.refused(
            "export_photo",
            json!({"path":"good.png","output":"new.jpg","edits":edits}),
            why,
        );
    }
    for (path, white, why) in [
        (
            "mono.dng",
            json!({"mode":"custom","temperature":5000,"tint":0}),
            "color raw",
        ),
        (
            "color.dng",
            json!({"mode":"custom","temperature":1999,"tint":0}),
            "temperature",
        ),
        (
            "color.dng",
            json!({"mode":"custom","temperature":5000,"tint":0.06}),
            "tint",
        ),
        (
            "color.dng",
            json!({"mode":"offset","mired":1,"tint":0}),
            "picture",
        ),
    ] {
        host.refused(
            "preview_photo",
            json!({"path":path,"edits":{"white_balance":white}}),
            why,
        );
    }
    for (output, why) in [
        ("none/file.jpg", "directory"),
        ("file.bmp", "output"),
        ("", "output"),
    ] {
        host.refused(
            "export_photo",
            json!({"path":"good.png","output":output}),
            why,
        );
    }
    host.refused(
        "export_photo",
        json!({"path":"good.png","output":"new.jpg","long_edge":15}),
        "long_edge",
    );
    assert!(
        !dir.join("new.jpg").exists()
            && !dir.join("none").exists()
            && !dir.join("file.bmp").exists()
    );
    let (_, restored) = host.preview(
        json!({"path":"good.png","long_edge":16,"edits":{"white_balance":{"mode":"as_shot"}}}),
    );
    assert_eq!(restored.dimensions(), (16, 10));
    let (limits, pixels) = host.preview(json!({
        "path":"good.png", "edits":{"blacks":0.3, "clarity":0.15, "straighten":-0.2}
    }));
    assert_eq!(limits["controls"]["blacks"], 0.3);
    let (_, replay) = host.preview(json!({"path":"good.png","edits":limits["controls"]}));
    assert!(
        pixels == replay,
        "the reported slider values must be reusable"
    );
    host.close();
}
