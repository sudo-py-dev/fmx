use super::*;
#[test]
fn card_menu_button_shows_on_hover_focus_or_open_menu_only() {
    assert!(!actions_visible(false, false, false));
    assert!(actions_visible(true, false, false));
    assert!(actions_visible(false, true, false));
    assert!(actions_visible(false, false, true));
}

#[test]
fn scoped_cards_wrap_inside_both_window_edges_in_ltr_and_rtl() {
    for width in [180.0, 360.0, 520.0, 780.0, 1240.0, 1615.0] {
        for align in [egui::Align::Min, egui::Align::Max] {
            let ctx = egui::Context::default();
            crate::icons::install(&ctx);
            for _ in 0..3 {
                ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 600.0))), ..Default::default() }, |ui| {
                    ui.with_layout(egui::Layout::top_down(align), |ui| {
                        egui::ScrollArea::vertical().max_height(500.0).show(ui, |ui| {
                            let bounds = ui.available_rect_before_wrap();
                            let card_width = card_width(ui);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = CARD_GAP;
                                for (index, format) in crate::catalog::ImageFormat::ALL.into_iter().enumerate() {
                                    let card = tool_card_cell(ui, card_width, |ui| ui.push_id(index, |ui| {
                                        tool_card(ui, card_width, crate::art::tool(crate::catalog::Tool::ToImage(format)), format.label(), "", false)
                                    }).inner).inner;
                                    assert!(card.rect.left() >= bounds.left() - 0.5 && card.rect.right() <= bounds.right() + 0.5,
                                        "width={width}, align={align:?}, card={:?}, bounds={bounds:?}", card.rect);
                                }
                            });
                        });
                    });
                }).textures_delta.clear();
            }
        }
    }
}
