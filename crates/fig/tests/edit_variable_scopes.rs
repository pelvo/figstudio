//! Variable scopes (which fields a variable may drive) and code syntax per platform.

use std::path::PathBuf;

use figstudio_fig::edit::{
    BindField, CodePlatform, EditOp, History, VarScope, VarType, VarValue, execute_edit_ops,
};
use figstudio_fig::{Document, Guid, Val};

struct Fx {
    doc: Document,
    h: History,
    page: Guid,
}

impl Fx {
    fn new() -> Fx {
        let doc = Document::open(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig"),
        )
        .unwrap();
        let page = doc.pages[0];
        Fx {
            doc,
            h: History::new(50),
            page,
        }
    }

    fn run(&mut self, ops: Vec<EditOp>) -> Result<Vec<Guid>, String> {
        execute_edit_ops(&mut self.doc, &mut self.h, &ops, None, None, false)
            .map(|r| r.0.created_ids)
            .map_err(|e| e.to_string())
    }

    fn rect(&mut self) -> Guid {
        let page = self.page;
        self.run(vec![EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
            corner_radius: 0.0,
            fill_hex: Some("#FFFFFF".into()),
            count: None,
            star_inner_scale: None,
        }])
        .unwrap()[0]
    }

    fn data(&self, id: Guid) -> &Val {
        &self.doc.node(id).unwrap().data
    }

    /// A collection with one number variable, `radius`, of value 4.
    fn radius(&mut self) -> Guid {
        let set = self
            .run(vec![EditOp::CreateVariableCollection {
                name: "Tokens".into(),
                modes: vec![],
            }])
            .unwrap()[0];
        self.run(vec![EditOp::CreateVariable {
            collection: set,
            name: "radius".into(),
            kind: VarType::Number,
            value: VarValue::Number(4.0),
        }])
        .unwrap()[0]
    }
}

fn scope_names(f: &Fx, variable: Guid) -> Vec<String> {
    f.data(variable)
        .get("variableScopes")
        .map(|s| {
            s.items()
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn syntax_of(f: &Fx, variable: Guid, platform: &str) -> Option<String> {
    f.data(variable)
        .path(&["codeSyntax", "entries"])?
        .items()
        .iter()
        .find(|e| e.text("platform") == Some(platform))
        .and_then(|e| e.text("value").map(str::to_string))
}

#[test]
fn variable_scopes_and_code_syntax_are_stored_and_survive_save() {
    let mut f = Fx::new();
    let radius = f.radius();
    f.run(vec![EditOp::SetVariableScopes {
        variable: radius,
        scopes: vec![VarScope::CornerRadius, VarScope::Gap],
    }])
    .unwrap();
    assert_eq!(scope_names(&f, radius), ["CORNER_RADIUS", "GAP"]);

    f.run(vec![
        EditOp::SetVariableCodeSyntax {
            variable: radius,
            platform: CodePlatform::Web,
            value: Some("--radius-m".into()),
        },
        EditOp::SetVariableCodeSyntax {
            variable: radius,
            platform: CodePlatform::Ios,
            value: Some("radiusM".into()),
        },
    ])
    .unwrap();
    assert_eq!(syntax_of(&f, radius, "WEB").as_deref(), Some("--radius-m"));
    assert_eq!(syntax_of(&f, radius, "iOS").as_deref(), Some("radiusM"));
    assert_eq!(syntax_of(&f, radius, "ANDROID"), None);

    // Changing one platform keeps the others; `null` removes that platform only.
    f.run(vec![EditOp::SetVariableCodeSyntax {
        variable: radius,
        platform: CodePlatform::Web,
        value: None,
    }])
    .unwrap();
    assert_eq!(syntax_of(&f, radius, "WEB"), None);
    assert_eq!(syntax_of(&f, radius, "iOS").as_deref(), Some("radiusM"));

    // Refused: an empty scope list (use all_scopes) and a blank code syntax value.
    assert!(
        f.run(vec![EditOp::SetVariableScopes {
            variable: radius,
            scopes: vec![],
        }])
        .is_err()
    );
    assert!(
        f.run(vec![EditOp::SetVariableCodeSyntax {
            variable: radius,
            platform: CodePlatform::Android,
            value: Some("  ".into()),
        }])
        .is_err()
    );

    // The stored fields survive writing the file and reading it back.
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    let node = reopened.node(radius).unwrap();
    assert_eq!(
        node.data
            .get("variableScopes")
            .unwrap()
            .items()
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect::<Vec<_>>(),
        ["CORNER_RADIUS", "GAP"]
    );
    assert_eq!(
        node.data
            .path(&["codeSyntax", "entries"])
            .unwrap()
            .items()
            .len(),
        1
    );
}

#[test]
fn bind_refuses_a_field_the_variable_scopes_exclude() {
    let mut f = Fx::new();
    let a = f.rect();
    let radius = f.radius();
    f.run(vec![EditOp::SetVariableScopes {
        variable: radius,
        scopes: vec![VarScope::TextContent],
    }])
    .unwrap();

    let radius_before = f.data(a).num("cornerRadius");
    let refused = f.run(vec![EditOp::BindVariable {
        target: a,
        field: BindField::CornerRadius,
        variable: Some(radius),
    }]);
    assert!(refused.is_err(), "corner radius is outside the scopes");
    assert_eq!(
        f.data(a).num("cornerRadius"),
        radius_before,
        "document unchanged"
    );
    assert!(f.data(a).get("variableConsumptionMap").is_none());

    // A scope that allows the field binds; all_scopes allows every field.
    f.run(vec![EditOp::SetVariableScopes {
        variable: radius,
        scopes: vec![VarScope::CornerRadius],
    }])
    .unwrap();
    f.run(vec![EditOp::BindVariable {
        target: a,
        field: BindField::CornerRadius,
        variable: Some(radius),
    }])
    .unwrap();
    assert_eq!(f.data(a).num("cornerRadius"), Some(4.0));
    assert!(
        f.run(vec![EditOp::BindVariable {
            target: a,
            field: BindField::Opacity,
            variable: Some(radius),
        }])
        .is_err(),
        "opacity is outside a corner-radius scope"
    );
    f.run(vec![EditOp::SetVariableScopes {
        variable: radius,
        scopes: vec![VarScope::AllScopes],
    }])
    .unwrap();
    assert!(
        f.run(vec![EditOp::BindVariable {
            target: a,
            field: BindField::Opacity,
            variable: Some(radius),
        }])
        .is_ok()
    );
}

#[test]
fn colour_bind_refuses_a_paint_the_variable_scopes_exclude() {
    let mut f = Fx::new();
    let a = f.rect();
    let set = f
        .run(vec![EditOp::CreateVariableCollection {
            name: "Brand".into(),
            modes: vec![],
        }])
        .unwrap()[0];
    let brand = f
        .run(vec![EditOp::CreateVariable {
            collection: set,
            name: "brand".into(),
            kind: VarType::Color,
            value: VarValue::Color("#336699".into()),
        }])
        .unwrap()[0];
    f.run(vec![EditOp::SetVariableScopes {
        variable: brand,
        scopes: vec![VarScope::Stroke],
    }])
    .unwrap();
    let bind_fill = EditOp::BindPaintVariable {
        target: a,
        field: "fillPaints".into(),
        paint_index: 0,
        variable: Some(brand),
    };
    assert!(
        f.run(vec![bind_fill.clone()]).is_err(),
        "stroke-only variable on a fill"
    );
    assert!(
        f.data(a).get("fillPaints").unwrap().items()[0]
            .get("colorVar")
            .is_none()
    );

    f.run(vec![EditOp::SetVariableScopes {
        variable: brand,
        scopes: vec![VarScope::FrameFill],
    }])
    .unwrap();
    f.run(vec![bind_fill]).unwrap();
}
