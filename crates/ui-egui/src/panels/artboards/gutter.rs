//! The Artboard tool's Gutter field (fork addition, in its own file to keep upstream rebases
//! clean): how far apart a moved or resized artboard snaps from its neighbours, in the General
//! unit. 0 turns gutter snapping off. It sets the tool's `gutter` option through
//! `tool.setOption`, so automation reaches it the same way.

use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::Field;
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::json;

use crate::VectorcraftApp;

/// The largest gutter the field takes, in points (the tool clamps to the same).
const MAX_GUTTER: f64 = 10_000.0;

pub(crate) fn field(app: &mut VectorcraftApp, ui: &mut Ui) {
    let gutter = app.session.tool_options_of("artboard")["gutter"].as_f64().unwrap_or(0.0);
    let lengths = crate::canvas::rulers::general_lengths(app);
    let mut set = None;
    Field::new(tl!("Gutter:")).id_salt("ab-gutter").show(ui, |ui, _| {
        let field = NumberField::length(tl!("Gutter"), Bind::given(Some(gutter)), lengths).range(0.0..=MAX_GUTTER);
        if let Some(v) = field.show(ui).value().copied().flatten() {
            set = Some(v.clamp(0.0, MAX_GUTTER));
        }
    });
    if let Some(v) = set.filter(|v| *v != gutter) {
        app.run("tool.setOption", json!({ "tool": "artboard", "key": "gutter", "value": v })).ok();
    }
}
