//! Controls for selecting and managing references under Image Overview.

use egui::{Button, RichText, ScrollArea, Ui};

use super::ReviewMarginAction;
use crate::canvas::CanvasState;

pub(super) fn render_overview_references(
    ui: &mut Ui,
    canvas: &CanvasState,
    actions: &mut Vec<ReviewMarginAction>,
) {
    let mut references =
        canvas.scene.annotations.iter().filter(|item| item.is_overview_reference()).peekable();
    if references.peek().is_some() {
        ScrollArea::vertical()
            .id_salt("overview_references")
            .max_height(72.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for item in references {
                        let selected = canvas.scene.is_annotation_selected(item.id);
                        let response = ui
                            .push_id(item.id, |ui| {
                                ui.add(
                                    Button::new(
                                        RichText::new(item.marker_tag())
                                            .size(11.0)
                                            .strong()
                                            .color(item.color),
                                    )
                                    .selected(selected),
                                )
                            })
                            .inner
                            .on_hover_text("Select on canvas. Right-click to unlink.");
                        if response.clicked() {
                            actions.push(ReviewMarginAction::SelectOverviewReference(item.id));
                        }
                        response.context_menu(|ui| {
                            if ui.button("Remove from Overview").clicked() {
                                actions.push(ReviewMarginAction::RemoveOverviewReference(item.id));
                                ui.close();
                            }
                        });
                    }
                })
            });
    }
    if ui
        .add_enabled(
            canvas.can_link_selection_to_overview(),
            Button::new(RichText::new("Add selected to Overview").size(11.0)),
        )
        .on_disabled_hover_text("Select an annotation on the canvas first")
        .clicked()
    {
        actions.push(ReviewMarginAction::LinkSelectedToOverview);
    }
}
