//! The installed font families and the styles each has, for the Text section's dropdowns.

#[cfg(not(target_arch = "wasm32"))]
fn database() -> &'static fontdb::Database {
    static DB: std::sync::OnceLock<fontdb::Database> = std::sync::OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

/// Every installed family, sorted. Empty in the browser (the page lists no installed fonts).
pub(super) fn families() -> Vec<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static FAMILIES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        FAMILIES
            .get_or_init(|| {
                let mut names: Vec<String> = database()
                    .faces()
                    .filter_map(|f| f.families.first().map(|(name, _)| name.clone()))
                    .collect();
                names.sort_by_key(|n| n.to_lowercase());
                names.dedup();
                names
            })
            .clone()
    }
    #[cfg(target_arch = "wasm32")]
    {
        Vec::new()
    }
}

/// Figma's name for a weight and slant ("Semi Bold", "Bold Italic", "Italic").
fn style_name(weight: u16, italic: bool) -> String {
    let base = match weight {
        ..=150 => "Thin",
        151..=250 => "Extra Light",
        251..=350 => "Light",
        351..=450 => "Regular",
        451..=550 => "Medium",
        551..=650 => "Semi Bold",
        651..=750 => "Bold",
        751..=850 => "Extra Bold",
        _ => "Black",
    };
    match (base, italic) {
        ("Regular", true) => "Italic".to_owned(),
        (base, true) => format!("{base} Italic"),
        (base, false) => base.to_owned(),
    }
}

/// A variable-font axis of an installed family: its tag and range.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FontAxis {
    pub tag: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

/// The variable-font axes of the first installed face of `family`. Empty when the family is not
/// installed or its face is static.
pub(super) fn axes(family: &str) -> Vec<FontAxis> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let db = database();
        let Some(id) = db
            .faces()
            .find(|f| f.families.iter().any(|(name, _)| name.as_str() == family))
            .map(|f| f.id)
        else {
            return Vec::new();
        };
        db.with_face_data(id, |data, index| {
            let Ok(face) = ttf_parser::Face::parse(data, index) else {
                return Vec::new();
            };
            face.variation_axes()
                .into_iter()
                .map(|axis| FontAxis {
                    tag: axis.tag.to_string(),
                    min: axis.min_value,
                    default: axis.def_value,
                    max: axis.max_value,
                })
                .collect()
        })
        .unwrap_or_default()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = family;
        Vec::new()
    }
}

/// The styles `family` has installed, lightest first. Empty when it is not installed.
pub(super) fn styles(family: &str) -> Vec<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut found: Vec<(u16, bool)> = database()
            .faces()
            .filter(|f| f.families.iter().any(|(name, _)| name == family))
            .map(|f| (f.weight.0, f.style != fontdb::Style::Normal))
            .collect();
        found.sort_unstable();
        found.dedup();
        let mut names: Vec<String> = found
            .into_iter()
            .map(|(weight, italic)| style_name(weight, italic))
            .collect();
        names.dedup();
        names
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = family;
        Vec::new()
    }
}

/// The styles to offer for `family`: those installed, then the usual ladder, and always the
/// `current` one.
pub(super) fn style_options(family: Option<&str>, current: Option<&str>) -> Vec<String> {
    let mut names = family.map(styles).unwrap_or_default();
    // The usual ladder too, so a layer can be set to a style this machine lacks (it is drawn
    // with a fallback until the font is installed).
    for usual in [
        "Light",
        "Regular",
        "Medium",
        "Semi Bold",
        "Bold",
        "Italic",
        "Bold Italic",
    ] {
        if !names.iter().any(|n| n == usual) {
            names.push(usual.to_owned());
        }
    }
    if let Some(current) = current
        && !names.iter().any(|n| n == current)
    {
        names.insert(0, current.to_owned());
    }
    names
}

#[cfg(test)]
mod tests {
    use super::style_name;

    #[test]
    fn weights_and_slants_get_figmas_style_names() {
        assert_eq!(style_name(400, false), "Regular");
        assert_eq!(style_name(400, true), "Italic");
        assert_eq!(style_name(600, false), "Semi Bold");
        assert_eq!(style_name(700, true), "Bold Italic");
        assert_eq!(style_name(200, false), "Extra Light");
        assert_eq!(style_name(900, false), "Black");
    }
}
