use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use figstudio_fig::{Document, Val};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/structure.fig"
);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("figstudio-cli-{}-{id}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_figstudio-cli"))
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn assert_success(output: Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    text(&output.stdout)
}

fn assert_usage_error(args: &[&str], expected: &str) {
    let output = cli(args);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains(expected), "{stderr}");
    assert!(stderr.contains("USAGE:"), "{stderr}");
}

#[test]
fn unknown_command_is_usage_error_before_opening_file() {
    for args in [
        vec!["not-a-command"],
        vec!["not-a-command", "target/rustcli/missing.fig"],
    ] {
        assert_usage_error(&args, "unknown command not-a-command");
    }
}

#[test]
fn help_and_usage_errors_have_expected_exit_codes() {
    for help in ["--help", "-h", "help"] {
        assert!(assert_success(cli(&[help])).contains("USAGE:"));
    }
    assert_usage_error(&[], "missing command");
    assert_usage_error(&["unknown"], "unknown command unknown");
    assert_usage_error(&["info", FIXTURE, "--wat"], "unknown option --wat");
    for (flag, message) in [
        ("--page", "--page needs a value"),
        ("--node", "--node needs a value"),
        ("--scale", "--scale needs a value"),
        ("--depth", "--depth needs a value"),
        ("--background", "--background needs a value"),
        ("--copies", "--copies needs a value"),
        ("--pages", "--pages needs a value"),
        ("-o", "-o needs a value"),
    ] {
        assert_usage_error(&["info", FIXTURE, flag], message);
    }
    assert_usage_error(
        &["info", FIXTURE, "--node", "bad"],
        "node id must look like 12:34",
    );
    assert_usage_error(
        &["info", FIXTURE, "--depth", "bad"],
        "--depth must be a number",
    );
    assert_usage_error(
        &["info", FIXTURE, "--scale", "bad"],
        "--scale must be a number",
    );
    assert_usage_error(&["info", FIXTURE, "--scale", "33"], "between 0.01 and 32");
    for flag in ["--copies", "--pages"] {
        assert_usage_error(
            &["synth", FIXTURE, "-o", "out.fig", flag, "0"],
            "between 1 and 1000000",
        );
    }
    assert_usage_error(&["info", FIXTURE, "extra"], "unexpected argument extra");
    assert_usage_error(&["doctor"], "missing .fig file");
    let doctor = cli(&["doctor", FIXTURE]);
    assert_eq!(doctor.status.code(), Some(0), "{}", text(&doctor.stderr));
    assert!(text(&doctor.stdout).contains("reads back identical: yes"));
}

#[test]
fn output_commands_require_an_output_path_before_opening_input() {
    for (command, message) in [
        ("thumbnail", "thumbnail needs -o"),
        ("resave", "resave needs -o"),
        ("synth", "synth needs -o"),
    ] {
        assert_usage_error(&[command, "target/rustcli/missing.fig"], message);
    }
}

#[test]
fn valid_command_with_missing_or_malformed_input_is_runtime_error() {
    let dir = TempDir::new();
    let malformed = dir.file("broken.fig");
    fs::write(&malformed, b"not a fig archive").unwrap();
    for file in [dir.file("missing.fig"), malformed] {
        let output = cli(&["info", file.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
        assert!(!text(&output.stderr).contains("USAGE:"));
    }
}

#[test]
fn info_and_tree_report_document_structure() {
    let info = assert_success(cli(&["info", FIXTURE]));
    assert!(info.contains("format:   fig-kiwi v48"), "{info}");
    assert!(info.contains("nodes:    26"), "{info}");
    assert!(info.contains("1. Page 1"), "{info}");

    let tree = assert_success(cli(&["tree", FIXTURE, "--depth", "1"]));
    assert!(tree.contains("CANVAS \"Page 1\""), "{tree}");
    assert!(tree.contains("… "), "{tree}");
}

#[test]
fn tree_walk_is_bounded_by_requested_depth_on_deep_documents() {
    let dir = TempDir::new();
    let deep = dir.file("deep.fig");
    let mut doc = Document::open(FIXTURE).unwrap();
    let page = doc.pages[0];
    let template = doc
        .nodes
        .iter()
        .find(|node| node.kind == "FRAME")
        .unwrap()
        .clone();
    let mut nodes = doc.nodes.clone();
    let mut parent = page;
    for i in 0..20_000u32 {
        let id = figstudio_fig::Guid(99, i + 1);
        let mut data = template.data.clone();
        data.set("guid", id.to_val());
        let mut parent_index = figstudio_fig::Obj::new();
        parent_index.insert("guid", parent.to_val());
        parent_index.insert("position", Val::Str(format!("{i:06}")));
        data.set("parentIndex", Val::Obj(parent_index));
        nodes.push(figstudio_fig::Node::from_data(data).unwrap());
        parent = id;
    }
    doc.set_nodes(nodes).unwrap();
    doc.save(&deep).unwrap();
    let tree = assert_success(cli(&["tree", deep.to_str().unwrap(), "--depth", "1"]));
    assert!(tree.lines().count() < 100);
}

#[test]
fn invalid_page_node_and_background_are_runtime_errors() {
    for args in [
        vec!["tree", FIXTURE, "--page", "999"],
        vec!["render", FIXTURE, "--node", "999:999"],
        vec!["render", FIXTURE, "--background", "purple"],
    ] {
        let output = cli(&args);
        assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
        assert!(!text(&output.stderr).contains("USAGE:"));
    }
}

#[test]
fn render_and_thumbnail_write_readable_pngs() {
    let dir = TempDir::new();
    let render = dir.file("render.png");
    let output = cli(&["render", FIXTURE, "-o", render.to_str().unwrap()]);
    let stdout = assert_success(output);
    let size = stdout
        .lines()
        .next()
        .and_then(|line| line.rsplit_once(' '))
        .map(|(_, size)| size)
        .expect("render prints output dimensions");
    let (width, height) = size.split_once('x').expect("width x height");
    assert_png(
        &render,
        Some((width.parse().unwrap(), height.parse().unwrap())),
    );

    let thumb = dir.file("thumbnail.png");
    assert_success(cli(&["thumbnail", FIXTURE, "-o", thumb.to_str().unwrap()]));
    assert_png(&thumb, None);
}

#[test]
fn render_writes_svg_from_the_extension_or_the_format_flag() {
    let dir = TempDir::new();
    let png = dir.file("page.png");
    let png_out = assert_success(cli(&["render", FIXTURE, "-o", png.to_str().unwrap()]));
    let size = png_out
        .lines()
        .next()
        .and_then(|l| l.rsplit_once(' '))
        .unwrap()
        .1
        .to_owned();
    let (w, h) = size.split_once('x').unwrap();
    let by_extension = dir.file("page.svg");
    let stdout = assert_success(cli(&[
        "render",
        FIXTURE,
        "-o",
        by_extension.to_str().unwrap(),
    ]));
    assert!(stdout.contains("bytes of SVG"), "{stdout}");
    let svg = fs::read_to_string(&by_extension).unwrap();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    // Same box as the PNG render at the same scale and padding.
    assert!(
        svg.contains(&format!(r#"width="{w}" height="{h}""#)),
        "{w}x{h}"
    );
    let by_flag = dir.file("page.out");
    assert_success(cli(&[
        "render",
        FIXTURE,
        "--format",
        "svg",
        "-o",
        by_flag.to_str().unwrap(),
    ]));
    assert_eq!(fs::read_to_string(&by_flag).unwrap(), svg);
}

fn assert_png(path: &PathBuf, expected_dimensions: Option<(u32, u32)>) {
    let image = image::open(path).unwrap_or_else(|error| panic!("invalid PNG: {error}"));
    let dimensions = image.into_rgba8().dimensions();
    assert!(dimensions.0 > 0 && dimensions.1 > 0, "empty PNG dimensions");
    if let Some(expected) = expected_dimensions {
        assert_eq!(dimensions, expected, "render output dimensions");
    }
}

#[test]
fn resave_and_synth_outputs_reopen_with_expected_content() {
    let dir = TempDir::new();
    let resaved = dir.file("resaved.fig");
    let stdout = assert_success(cli(&["resave", FIXTURE, "-o", resaved.to_str().unwrap()]));
    assert!(stdout.contains("reads back identical"), "{stdout}");
    let info = assert_success(cli(&["info", resaved.to_str().unwrap()]));
    assert!(info.contains("nodes:    26"), "{info}");
    assert!(info.contains("1. Page 1"), "{info}");

    let synthesized = dir.file("synth.fig");
    assert_success(cli(&[
        "synth",
        FIXTURE,
        "-o",
        synthesized.to_str().unwrap(),
        "--copies",
        "2",
        "--pages",
        "2",
    ]));
    let output = Document::open(&synthesized).unwrap();
    let copies: Vec<_> = output
        .nodes
        .iter()
        .filter(|node| node.id.0 == 3_000_000_000)
        .collect();
    let local_ids: std::collections::HashSet<_> = copies.iter().map(|node| node.id.1).collect();
    assert_eq!(copies.len(), 23);
    assert_eq!(local_ids.len(), copies.len(), "copied local ids collided");
    let info = assert_success(cli(&["info", synthesized.to_str().unwrap()]));
    assert!(info.contains("nodes:    96"), "{info}");
    assert!(info.contains("1. Page 1"), "{info}");
    assert!(info.contains("2. Stress page 2"), "{info}");
}

#[test]
fn trace_logging_goes_to_stderr_only_and_leaks_no_document_names() {
    let plain = cli(&["info", FIXTURE]);
    let traced = Command::new(env!("CARGO_BIN_EXE_figstudio-cli"))
        .args(["info", FIXTURE])
        .env("RUST_LOG", "trace")
        .output()
        .unwrap();
    assert_eq!(traced.status.code(), Some(0), "{}", text(&traced.stderr));
    assert_eq!(plain.stdout, traced.stdout, "stdout must be data only");

    let stderr = text(&traced.stderr);
    assert!(!stderr.is_empty(), "RUST_LOG=trace should log something");
    let doc = Document::open(FIXTURE).unwrap();
    let names: Vec<&str> = doc
        .nodes
        .iter()
        .map(|n| n.name.as_str())
        .filter(|n| n.len() >= 4)
        .collect();
    assert!(!names.is_empty());
    for name in names {
        assert!(!stderr.contains(name), "stderr leaks {name:?}:\n{stderr}");
    }
}

#[test]
fn truncated_fig_fails_with_a_one_line_message() {
    let dir = TempDir::new();
    let mut bytes = fs::read(FIXTURE).unwrap();
    bytes.truncate(bytes.len() / 2);
    let truncated = dir.file("truncated.fig");
    fs::write(&truncated, bytes).unwrap();

    let output = cli(&["info", truncated.to_str().unwrap()]);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(output.stdout.is_empty());
    assert_eq!(stderr.trim_end().lines().count(), 1, "{stderr}");
    assert!(stderr.starts_with("figstudio-cli: "), "{stderr}");
}

#[test]
fn missing_file_names_its_cause_once() {
    let dir = TempDir::new();
    let missing = dir.file("absent.fig");

    let output = cli(&["info", missing.to_str().unwrap()]);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    // The decoder's message, then the OS cause, and the cause not repeated.
    assert!(
        stderr.starts_with("figstudio-cli: cannot read file: "),
        "{stderr}"
    );
    assert_eq!(stderr.matches("(os error").count(), 1, "{stderr}");
}

#[test]
fn clip_decode_preserves_images_in_archive_and_keeps_raw_canvas_without_images() {
    use figstudio_fig::edit::{EditOp, History, execute_edit_ops, execute_import_image};
    use figstudio_fig::sha1::sha1_hex;
    use std::io::Cursor;

    let dir = TempDir::new();
    let src_path = dir.file("clip_src.fig");

    let mut doc = Document::open(FIXTURE).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(8);

    // Build real PNG bytes and import them into a rectangle node.
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([24, 180, 90, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();
    let (png_hash, _) = execute_import_image(&mut doc, &mut history, png_bytes.clone()).unwrap();
    assert_eq!(png_hash, sha1_hex(&png_bytes));

    let img_rect = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: page,
            name: Some("PNG Rect".into()),
            x: 10.0,
            y: 10.0,
            width: 32.0,
            height: 32.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetImageFill {
            target: img_rect,
            sha1_hex: png_hash.clone(),
            scale_mode: "FILL".into(),
            opacity: 1.0,
        }],
        None,
        None,
        false,
    )
    .unwrap();

    let plain_rect = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: page,
            name: Some("Plain Rect".into()),
            x: 60.0,
            y: 10.0,
            width: 32.0,
            height: 32.0,
            corner_radius: 0.0,
            fill_hex: Some("#336699".into()),
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    doc.save(&src_path).unwrap();

    // 1. Image-carrying HTML -> clip decode writes an importable .fig ZIP archive with exact PNG bytes.
    let img_html = dir.file("img.html");
    let img_fig = dir.file("img_decoded.fig");
    assert_success(cli(&[
        "clip",
        src_path.to_str().unwrap(),
        "--node",
        &img_rect.to_string(),
        "-o",
        img_html.to_str().unwrap(),
    ]));
    assert_success(cli(&[
        "clip",
        img_html.to_str().unwrap(),
        "-o",
        img_fig.to_str().unwrap(),
    ]));
    let raw_img_fig = fs::read(&img_fig).unwrap();
    assert!(
        raw_img_fig.starts_with(b"PK"),
        "image-carrying clip decode must emit a .fig ZIP archive"
    );
    let reopened = Document::open(&img_fig).unwrap();
    assert_eq!(reopened.images.get(&png_hash), Some(&png_bytes));
    let decoded_png = image::load_from_memory(&reopened.images[&png_hash])
        .unwrap()
        .to_rgba8();
    assert_eq!(decoded_png.dimensions(), (4, 4));
    assert_eq!(decoded_png.get_pixel(0, 0).0, [24, 180, 90, 255]);

    // Decoded archive must also work through CLI info/render and lazy open.
    assert_success(cli(&["info", img_fig.to_str().unwrap()]));
    let rendered = dir.file("img_decoded.png");
    assert_success(cli(&[
        "render",
        img_fig.to_str().unwrap(),
        "-o",
        rendered.to_str().unwrap(),
    ]));
    assert_png(&rendered, None);
    let lazy_reopened = Document::open_lazy(&img_fig).unwrap();
    assert!(lazy_reopened.lazy_images.contains_key(&png_hash));

    // 2. Image-free HTML -> clip decode retains exact raw fig-kiwi canvas bytes.
    let plain_html = dir.file("plain.html");
    let plain_fig = dir.file("plain_decoded.fig");
    assert_success(cli(&[
        "clip",
        src_path.to_str().unwrap(),
        "--node",
        &plain_rect.to_string(),
        "-o",
        plain_html.to_str().unwrap(),
    ]));
    let plain_payload =
        figstudio_fig::clipboard::decode_clipboard_html(&fs::read_to_string(&plain_html).unwrap())
            .unwrap();
    assert!(plain_payload.images.is_empty());
    assert_success(cli(&[
        "clip",
        plain_html.to_str().unwrap(),
        "-o",
        plain_fig.to_str().unwrap(),
    ]));
    let raw_plain_fig = fs::read(&plain_fig).unwrap();
    assert_eq!(
        raw_plain_fig, plain_payload.kiwi_bytes,
        "image-free clip decode must retain exact raw fig-kiwi bytes"
    );
    assert!(!raw_plain_fig.starts_with(b"PK"));
    assert!(Document::open(&plain_fig).unwrap().images.is_empty());
}

#[test]
fn clip_decode_requires_output_before_opening_input() {
    let temp = TempDir::new();
    let missing = temp.file("missing.html");
    let result = cli(&["clip", missing.to_str().unwrap()]);
    assert_eq!(result.status.code(), Some(2));
    assert!(text(&result.stderr).contains("clip decode needs -o"));
}

#[test]
fn clip_decode_rejects_invalid_image_free_canvas_without_overwriting_output() {
    let dir = TempDir::new();
    let bad_html = dir.file("bad.html");
    let out_fig = dir.file("existing.fig");
    let sentinel = b"keep-existing-output-untouched";
    fs::write(&out_fig, sentinel).unwrap();
    // Valid base64 of "not-a-fig" with no (figstudio-images) span.
    fs::write(
        &bad_html,
        "<meta charset=\"utf-8\"><span data-buffer=\"<!--(figma)bm90LWEtZmln(/figma)-->\"></span>",
    )
    .unwrap();

    let output = cli(&[
        "clip",
        bad_html.to_str().unwrap(),
        "-o",
        out_fig.to_str().unwrap(),
    ]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "expected runtime failure on invalid canvas bytes, stdout={} stderr={}",
        text(&output.stdout),
        text(&output.stderr)
    );
    assert_eq!(
        fs::read(&out_fig).unwrap(),
        sentinel,
        "invalid image-free clip decode must not overwrite existing output"
    );
}

#[cfg(unix)]
#[test]
fn clip_decode_preserves_existing_output_when_write_fails() {
    let dir = TempDir::new();
    let doc = Document::open(FIXTURE).unwrap();
    let page = doc.pages[0];
    let node = doc.children(page)[0];

    let html_path = dir.file("valid.html");
    assert_success(cli(&[
        "clip",
        FIXTURE,
        "--node",
        &node.to_string(),
        "-o",
        html_path.to_str().unwrap(),
    ]));
    let payload =
        figstudio_fig::clipboard::decode_clipboard_html(&fs::read_to_string(&html_path).unwrap())
            .unwrap();
    assert!(
        payload.kiwi_bytes.len() > 1024,
        "expected decoded clip payload > 1024 bytes, got {}",
        payload.kiwi_bytes.len()
    );

    let out_fig = dir.file("existing.fig");
    let sentinel = b"keep-existing-output-untouched";
    fs::write(&out_fig, sentinel).unwrap();

    // Limit file writes to 1 block (512 or 1024 bytes) while ignoring SIGXFSZ so `write` returns
    // EFBIG cleanly; atomic temp+sync+rename must fail without truncating `existing.fig`.
    let output = Command::new("sh")
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 1; exec \"$@\"",
            "--",
            env!("CARGO_BIN_EXE_figstudio-cli"),
            "clip",
            html_path.to_str().unwrap(),
            "-o",
            out_fig.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "expected clip decode to fail under RLIMIT_FSIZE, stdout={} stderr={}",
        text(&output.stdout),
        text(&output.stderr)
    );
    assert_eq!(
        fs::read(&out_fig).unwrap(),
        sentinel,
        "failed write during clip decode must preserve existing output file intact"
    );
    let leftovers: Vec<_> = fs::read_dir(&dir.0)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".saving"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "failed clip decode must clean up staged temp files: {leftovers:?}"
    );
}

#[cfg(unix)]
#[test]
fn clip_decode_creates_owner_only_output_and_preserves_existing_permissions() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = TempDir::new();
    let doc = Document::open(FIXTURE).unwrap();
    let page = doc.pages[0];
    let node = doc.children(page)[0];

    let html_path = dir.file("valid.html");
    assert_success(cli(&[
        "clip",
        FIXTURE,
        "--node",
        &node.to_string(),
        "-o",
        html_path.to_str().unwrap(),
    ]));

    // 1. Under a permissive umask (022), newly decoded clipboard output must still be created
    // with owner-only mode 0600 (proving the staging file itself is opened with mode 0600).
    let fresh_fig = dir.file("fresh.fig");
    let output = Command::new("sh")
        .args([
            "-c",
            "umask 022; exec \"$@\"",
            "--",
            env!("CARGO_BIN_EXE_figstudio-cli"),
            "clip",
            html_path.to_str().unwrap(),
            "-o",
            fresh_fig.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_success(output);
    let fresh_mode = fs::metadata(&fresh_fig).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        fresh_mode, 0o600,
        "staged clipboard decode must be created with owner-only mode 0600, got {:04o}",
        fresh_mode
    );

    // 2. Overwriting an existing file preserves its permissions (0640 and 0600).
    let group_fig = dir.file("group.fig");
    fs::write(&group_fig, b"old").unwrap();
    fs::set_permissions(&group_fig, fs::Permissions::from_mode(0o640)).unwrap();
    assert_success(cli(&[
        "clip",
        html_path.to_str().unwrap(),
        "-o",
        group_fig.to_str().unwrap(),
    ]));
    let group_mode = fs::metadata(&group_fig).unwrap().permissions().mode() & 0o777;
    assert_eq!(group_mode, 0o640);

    let private_fig = dir.file("private.fig");
    fs::write(&private_fig, b"old").unwrap();
    fs::set_permissions(&private_fig, fs::Permissions::from_mode(0o600)).unwrap();
    assert_success(cli(&[
        "clip",
        html_path.to_str().unwrap(),
        "-o",
        private_fig.to_str().unwrap(),
    ]));
    let private_mode = fs::metadata(&private_fig).unwrap().permissions().mode() & 0o777;
    assert_eq!(private_mode, 0o600);
}
