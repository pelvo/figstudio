//! Every shader of `tests/fixtures/shaders.fig` (fills and effects) run from its source
//! (`tests/fixtures/shader-sources`), as the renderer draws it. Their WebGPU use covers
//! multisampling, depth, mip views, `writeTexture` and several passes. Skipped without a GPU.
//! The fixture's images were removed, so effects run on the renderer's image placeholder.

use std::path::PathBuf;
use std::sync::Arc;

use figstudio_fig::{Document, Guid};
use figstudio_mcp_core::shaders::ShaderSource;
use figstudio_render::Renderer;
use figstudio_render::shader::ShaderFills;
use figstudio_shader::Fills;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn sources() -> Vec<ShaderSource> {
    let dir = root().join("shader-sources");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("shader sources") {
        let path = entry.unwrap().path();
        let files = ["main.ts", "features.json"]
            .iter()
            .map(|f| {
                (
                    (*f).to_owned(),
                    std::fs::read_to_string(path.join(f)).unwrap(),
                )
            })
            .collect();
        let label = path.file_name().unwrap().to_string_lossy().into_owned();
        out.push(ShaderSource::new(label, files));
    }
    out
}

fn gpu() -> bool {
    let probe = figstudio_shader::render(
        "export function render() {}",
        &serde_json::json!({}),
        1,
        1,
        0.0,
    );
    !probe.as_ref().is_err_and(|e| e.skips_test())
}

/// Fill layers (`fillPaints`) and effect layers (`effects`) of the fixture, with the shader.
const LAYERS: [(&str, &str); 11] = [
    ("1:14625", "mesh-gradient"),
    ("1:14627", "clouds"),
    ("157:1822", "moving-gradient"),
    ("1:14632", "pixelate"),
    ("1:14635", "bloom"),
    ("1:14638", "halftone"),
    ("1:14641", "pattern-refraction"),
    ("1:14644", "pixel-stretch"),
    ("156:1003", "crt-screen"),
    ("157:1803", "light-rays"),
    ("157:1819", "moving-blobs"),
];

#[test]
fn an_edited_circle_point_reaches_the_shader_after_reopening() {
    use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
    use figstudio_mcp_core::shaders;
    worker();
    if !gpu() {
        return;
    }
    let doc = Document::open(root().join("shaders.fig")).unwrap();
    let sources = sources();
    let mut verified = false;
    'layers: for node in &doc.nodes {
        for (index, paint) in node
            .data
            .get("fillPaints")
            .into_iter()
            .flat_map(|v| v.items())
            .enumerate()
        {
            let Some((source, params)) = shaders::program(&doc, paint, &sources) else {
                continue;
            };
            let Some(main) = source
                .files
                .iter()
                .find(|(name, _)| name == "main.ts")
                .map(|(_, text)| text)
            else {
                continue;
            };
            let baseline = figstudio_shader::render(main, &params, 100, 100, 0.0).unwrap();
            for point in
                figstudio_fig::edit::component_props::shader_fill_circle_points(&doc, paint)
            {
                let mut edited = doc.clone();
                execute_edit_ops(
                    &mut edited,
                    &mut History::new(2),
                    &[EditOp::SetShaderFillCirclePoint {
                        target: node.id,
                        index,
                        prop: point.prop,
                        center_x: f64::from(point.center[0]) + 20.0,
                        center_y: f64::from(point.center[1]) - 15.0,
                        radius: f64::from(point.radius) * 0.5,
                        angle: f64::from(point.angle) + 30.0,
                    }],
                    None,
                    None,
                    false,
                )
                .unwrap();
                let reopened = Document::from_bytes(&edited.to_bytes().unwrap()).unwrap();
                let paint = &reopened
                    .node(node.id)
                    .unwrap()
                    .data
                    .get("fillPaints")
                    .unwrap()
                    .items()[index];
                let (_, params) = shaders::program(&reopened, paint, &sources).unwrap();
                let changed = figstudio_shader::render(main, &params, 100, 100, 0.0).unwrap();
                if baseline.data() != changed.data() {
                    verified = true;
                    break 'layers;
                }
            }
        }
    }
    assert!(
        verified,
        "an edited, reopened circle point should change its shader output"
    );
}

#[test]
fn an_edited_select_reaches_the_shader_after_reopening() {
    use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
    use figstudio_mcp_core::shaders;
    worker();
    if !gpu() {
        return;
    }
    let doc = Document::open(root().join("shaders.fig")).unwrap();
    let sources = sources();
    let mut verified = false;
    'layers: for node in &doc.nodes {
        for (index, paint) in node
            .data
            .get("fillPaints")
            .into_iter()
            .flat_map(|v| v.items())
            .enumerate()
        {
            let Some((source, params)) = shaders::program(&doc, paint, &sources) else {
                continue;
            };
            let Some(main) = source
                .files
                .iter()
                .find(|(name, _)| name == "main.ts")
                .map(|(_, text)| text)
            else {
                continue;
            };
            let selects = figstudio_fig::edit::component_props::shader_fill_selects(&doc, paint);
            if selects.is_empty() {
                continue;
            }
            let baseline = figstudio_shader::render(main, &params, 100, 100, 0.0).unwrap();
            for select in selects {
                for option in select.options.iter().filter(|o| o.value != select.value) {
                    let mut edited = doc.clone();
                    execute_edit_ops(
                        &mut edited,
                        &mut History::new(2),
                        &[EditOp::SetShaderFillSelect {
                            target: node.id,
                            index,
                            prop: select.prop,
                            value: f64::from(option.value),
                        }],
                        None,
                        None,
                        false,
                    )
                    .unwrap();
                    let reopened = Document::from_bytes(&edited.to_bytes().unwrap()).unwrap();
                    let paint = &reopened
                        .node(node.id)
                        .unwrap()
                        .data
                        .get("fillPaints")
                        .unwrap()
                        .items()[index];
                    let (_, params) = shaders::program(&reopened, paint, &sources).unwrap();
                    let changed = figstudio_shader::render(main, &params, 100, 100, 0.0).unwrap();
                    if baseline.data() != changed.data() {
                        verified = true;
                        break 'layers;
                    }
                }
            }
        }
    }
    assert!(
        verified,
        "an edited, reopened select should change its shader output"
    );
}

#[test]
fn an_edited_bool_default_reaches_the_shader_after_reopening() {
    use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
    use figstudio_mcp_core::shaders;
    use std::collections::HashSet;
    worker();
    if !gpu() {
        return;
    }
    let doc = Document::open(root().join("shaders.fig")).unwrap();
    let sources = sources();
    let mut tested = HashSet::new();
    let mut differences = 0;
    for node in &doc.nodes {
        for (index, paint) in node
            .data
            .get("fillPaints")
            .into_iter()
            .flat_map(|v| v.items())
            .enumerate()
        {
            let Some((source, params)) = shaders::program(&doc, paint, &sources) else {
                continue;
            };
            let Some(main) = source
                .files
                .iter()
                .find(|(name, _)| name == "main.ts")
                .map(|(_, text)| text)
            else {
                continue;
            };
            let defaults =
                figstudio_fig::edit::component_props::shader_fill_boolean_defaults(&doc, paint);
            for default in defaults {
                if !tested.insert((default.component, default.prop)) {
                    continue;
                }
                let baseline = figstudio_shader::render(main, &params, 100, 100, 0.0).unwrap();
                let mut edited = doc.clone();
                execute_edit_ops(
                    &mut edited,
                    &mut History::new(2),
                    &[EditOp::SetShaderBoolDefault {
                        component: default.component,
                        prop: default.prop,
                        value: !default.value,
                    }],
                    None,
                    None,
                    false,
                )
                .unwrap();
                let reopened = Document::from_bytes(&edited.to_bytes().unwrap()).unwrap();
                let paint = &reopened
                    .node(node.id)
                    .unwrap()
                    .data
                    .get("fillPaints")
                    .unwrap()
                    .items()[index];
                let (_, params) = shaders::program(&reopened, paint, &sources).unwrap();
                let changed = figstudio_shader::render(main, &params, 100, 100, 0.0).unwrap();
                assert_ne!(
                    baseline.data(),
                    changed.data(),
                    "flipping bool default {} should change shader pixels",
                    default.label
                );
                differences += 1;
            }
        }
    }
    assert!(
        !tested.is_empty(),
        "expected resolvable CUSTOM_FILL bool defaults"
    );
    assert_eq!(
        differences,
        tested.len(),
        "every flipped bool should change pixels"
    );
    eprintln!(
        "verified {} bool defaults; {} pixel differences",
        tested.len(),
        differences
    );
}

#[test]
fn every_shader_in_the_file_is_drawn_instead_of_skipped() {
    worker();
    if !gpu() {
        return;
    }
    let doc = Document::open(root().join("shaders.fig")).unwrap();
    let fills: Arc<dyn ShaderFills> = Arc::new(Fills::new(sources()));
    // Every blank shader is listed, not only the first, so one run on a driver shows them all.
    let mut blank = Vec::new();
    for (id, name) in LAYERS {
        let guid: Guid = id.parse().unwrap();
        let draw = |host: Option<Arc<dyn ShaderFills>>| {
            let mut r = Renderer::new();
            r.shaders = host;
            r.render_export_complete(&doc, guid, 0.25, None, |_| None)
                .unwrap()
        };
        let without = draw(None);
        let with = draw(Some(fills.clone()));
        let skipped =
            |f: &figstudio_render::Frame| f.stats.unsupported_paints + f.stats.skipped_effects;
        assert_eq!(
            skipped(&with),
            0,
            "{name} ({id}) not drawn: {:?}",
            with.stats
        );
        assert!(skipped(&without) > 0, "{name} ({id})");
        // An effect on the flat image placeholder may leave it flat (a stretch of one colour).
        let fill = doc
            .node(guid)
            .unwrap()
            .data
            .get("effects")
            .is_none_or(|e| e.items().is_empty());
        if !fill {
            continue;
        }
        if with.pixmap.data_as_u8_slice() == without.pixmap.data_as_u8_slice() {
            blank.push(format!("{name} ({id})"));
        }
    }
    assert!(blank.is_empty(), "drew nothing: {blank:?}");
}

#[test]
fn gradient_stops_reach_the_shader_as_plain_colours() {
    worker();
    let doc = Document::open(root().join("shaders.fig")).unwrap();
    let paint = &doc
        .node("1:14627".parse().unwrap())
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .items()[0];
    let sources = sources();
    let (_, params) = figstudio_mcp_core::shaders::program(&doc, paint, &sources).unwrap();
    // Clouds reads stop.color.r…a (gradientParam); the file nests it as variable data.
    let stop = &params["skyColor"]["stops"][0];
    assert_eq!(stop["color"]["b"], 0.471, "{params}");
    assert_eq!(stop["position"], 0.0);
}

/// A shader whose output is its clock: red = frame.time / 1000.
fn clock_shader(animated: bool) -> ShaderSource {
    let main = "export default function Effect() {}
export function render(device, frame) {
  const e = device.createCommandEncoder();
  const p = e.beginRenderPass({ colorAttachments: [{ view: frame.output.createView(),
    loadOp: 'clear', clearValue: { r: (frame.time || 0) / 1000, g: 0, b: 0, a: 1 }, storeOp: 'store' }] });
  p.end();
  device.queue.submit([e.finish()]);
}";
    let features = format!("{{\"name\": \"clock\", \"version\": 2, \"isAnimated\": {animated}}}");
    ShaderSource::new(
        "clock".into(),
        vec![
            ("main.ts".into(), main.into()),
            ("features.json".into(), features),
        ],
    )
}

#[test]
fn animated_shaders_follow_the_playback_clock_and_still_ones_do_not() {
    worker();
    if !gpu() {
        return;
    }
    // A layer of the fixture whose fill is the shader, pointed at the clock shader by label.
    let doc = Document::open(root().join("shaders.fig")).unwrap();
    let paint = &doc
        .node("1:14622".parse().unwrap())
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .items()[1];
    let key = "c2b302fbdfce8a1ec92a5a80b10a5916ab506ed7";
    let red = |animated: bool, ms: f64| {
        let mut src = clock_shader(animated);
        src.label = key.into();
        let fills = Fills::new(vec![src]);
        match fills.fill(&doc, paint, 4, 4, ms) {
            figstudio_render::shader::Shaded::Drawn(p) => p.sample(1, 1).r,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(red(true, 0.0), 0);
    assert!(
        (i32::from(red(true, 500.0)) - 128).abs() <= 1,
        "{}",
        red(true, 500.0)
    );
    assert_eq!(red(false, 500.0), 0, "a still shader runs at time 0");
}

/// The shader process for these tests: this crate's worker binary (a test binary cannot be one).
fn worker() {
    figstudio_shader::set_worker_program(env!("CARGO_BIN_EXE_figstudio-shader-worker").into());
}
