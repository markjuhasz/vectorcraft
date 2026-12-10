//! AI Edit tool: drag a rectangle over the artwork to mark an area for an AI edit, or click a
//! box already marked to edit it again. Either way the tool asks the UI for its AI Edit popover
//! (`Dialog("aiEdit", {rect} | {id, rect})`), where the instruction is written and the comment
//! made (`comfyui.comment`) or changed; the drag itself changes nothing in the document.

use craft_geom::{Point, Rect};
use serde_json::json;
use vectorcraft_doc::{Document, NodeId};

use crate::shape::drag_rect;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

pub const ID: &str = "aiEdit";

/// The magenta the engine paints comment boxes with.
const MAGENTA: [u8; 3] = [230, 0, 126];

pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    (id == ID).then(|| Box::new(AiEditTool::default()) as Box<dyn Tool>)
}

/// The comment box under `p`: the topmost leaf of a visible layer named `@ai-edit…`.
fn box_at(doc: &Document, p: Point) -> Option<(NodeId, Rect)> {
    let mut found = None;
    for layer in doc.layers.iter().filter(|l| l.visible && l.name.as_deref().is_some_and(|n| n.trim_start().to_lowercase().starts_with("@ai-edit"))) {
        layer.walk(&mut |n| {
            if n.children().is_none()
                && let Some(r) = doc.bounds_of(&[n.id], false)
                && r.contains(p)
            {
                found = Some((n.id, r));
            }
        });
    }
    found
}

#[derive(Default)]
pub struct AiEditTool {
    start: Option<Point>,
    last: Point,
    dragged: bool,
}

impl Tool for AiEditTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Down => {
                (self.start, self.last, self.dragged) = (Some(ev.pos), ev.pos, false);
                vec![]
            }
            PointerKind::Drag => {
                if let Some(s) = self.start {
                    self.last = ev.pos;
                    self.dragged |= ev.pos.distance(s) >= cx.tol(3.0);
                }
                vec![]
            }
            PointerKind::Up => {
                let Some(s) = self.start.take() else { return vec![] };
                if std::mem::take(&mut self.dragged) {
                    let r = drag_rect(s, ev.pos, ev.mods);
                    if r.width() > 1e-6 && r.height() > 1e-6 {
                        return vec![Action::Dialog(ID.into(), json!({ "rect": [r.x0, r.y0, r.width(), r.height()] }))];
                    }
                    return vec![];
                }
                match box_at(cx.doc, ev.pos) {
                    Some((id, r)) => vec![Action::Dialog(ID.into(), json!({ "id": id.0, "rect": [r.x0, r.y0, r.width(), r.height()] }))],
                    None => vec![Action::Status("Drag over the artwork to mark an area for AI Edit, or click a marked area to edit it".into())],
                }
            }
            _ => vec![],
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            self.start = None;
            self.dragged = false;
        }
        vec![]
    }

    fn overlays(&self, _cx: &ToolContext) -> Vec<Overlay> {
        match self.start {
            Some(s) if self.dragged => {
                let r = Rect::from_points(s, self.last);
                let c = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
                (0..4).map(|i| Overlay::Line { a: c[i], b: c[(i + 1) % 4], color: MAGENTA, dashed: true }).collect()
            }
            _ => vec![],
        }
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::Crosshair
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.start = None;
        self.dragged = false;
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_is_made_by_its_id() {
        assert_eq!(create(ID).map(|t| t.id()), Some(ID));
        assert!(create("slice").is_none());
    }
}
