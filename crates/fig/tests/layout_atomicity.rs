use std::path::Path;

use figstudio_fig::edit::autolayout::append_auto_layout_patches;
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::{Document, Guid, Node, Obj, Val};

fn id(i: u32) -> Guid {
    Guid(1, i)
}

fn xy(x: f64, y: f64) -> Val {
    Val::Obj(Obj::from([("x", Val::Float(x)), ("y", Val::Float(y))]))
}

fn node(
    i: u32,
    kind: &'static str,
    parent: Option<u32>,
    size: (f64, f64),
    fields: &[(&str, Val)],
) -> Node {
    let mut data = Obj::from([
        ("guid", id(i).to_val()),
        ("type", Val::Enum(kind)),
        ("size", xy(size.0, size.1)),
    ]);
    if let Some(parent) = parent {
        data.insert(
            "parentIndex",
            Val::Obj(Obj::from([
                ("guid", id(parent).to_val()),
                ("position", Val::Str(i.to_string())),
            ])),
        );
    }
    for (key, val) in fields {
        data.insert(key, val.clone());
    }
    Node::from_data(Val::Obj(data)).unwrap()
}

fn document(nodes: Vec<Node>) -> Document {
    let mut doc = Document::open(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig"),
    )
    .unwrap();
    let mut tree = vec![
        node(0, "DOCUMENT", None, (0., 0.), &[]),
        node(1, "CANVAS", Some(0), (0., 0.), &[]),
    ];
    tree.extend(nodes);
    doc.set_nodes(tree).unwrap();
    doc
}

fn baseline_metrics(y: f64) -> Val {
    Val::Obj(Obj::from([(
        "baselines",
        Val::Arr(vec![Val::Obj(Obj::from([("position", xy(0., y))]))]),
    )]))
}

fn baseline_row(second_fields: &[(&str, Val)]) -> Document {
    document(vec![
        node(
            2,
            "FRAME",
            Some(1),
            (80., 30.),
            &[
                ("stackMode", Val::Enum("HORIZONTAL")),
                ("stackCounterSizing", Val::Enum("RESIZE_TO_FIT")),
                ("stackCounterAlignItems", Val::Enum("BASELINE")),
            ],
        ),
        node(
            3,
            "TEXT",
            Some(2),
            (20., 30.),
            &[("derivedTextData", baseline_metrics(10.))],
        ),
        node(4, "TEXT", Some(2), (20., 20.), second_fields),
    ])
}

#[test]
fn unavailable_or_invalidated_baseline_metrics_reject_the_edit_atomically() {
    for fields in [
        vec![],
        vec![
            ("derivedTextData", baseline_metrics(18.)),
            ("stackChildPrimaryGrow", Val::Float(1.)),
        ],
    ] {
        let mut doc = baseline_row(&fields);
        let before = doc.to_bytes().unwrap();
        let rev = doc.revision;
        let mut history = History::new(4);
        let err = execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::Resize {
                target: id(2),
                width: 100.,
                height: 30.,
            }],
            None,
            None,
            false,
        )
        .unwrap_err();
        assert!(err.to_string().contains("BASELINE"), "{err}");
        assert_eq!(history.undo_len(), 0);
        assert_eq!(doc.revision, rev);
        assert_eq!(doc.to_bytes().unwrap(), before);
    }
}

#[test]
fn infallible_layout_builder_preserves_transaction_on_unsupported_boolean_resize() {
    let doc = document(vec![
        node(
            2,
            "FRAME",
            Some(1),
            (80., 30.),
            &[("stackMode", Val::Enum("HORIZONTAL"))],
        ),
        node(3, "RECTANGLE", Some(2), (20., 10.), &[]),
        node(
            4,
            "BOOLEAN_OPERATION",
            Some(2),
            (20., 10.),
            &[("stackChildPrimaryGrow", Val::Float(1.))],
        ),
    ]);
    let mut txn = Txn::new("existing");
    txn.add_blobs.push(vec![1]);
    assert_eq!(append_auto_layout_patches(&doc, Some(id(2)), &mut txn), 0);
    assert!(txn.patches.is_empty());
    assert_eq!(txn.add_blobs, [vec![1]]);
}
