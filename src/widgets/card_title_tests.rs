use super::*;
#[test]
fn long_tool_names_fit_in_two_lines_without_growing_cards() {
    let ctx = egui::Context::default();
    crate::icons::install(&ctx);
    for width in [CARD_SIZE.x, CARD_MAX_WIDTH] {
        for title in [
            "ניגון מהסוף להתחלה",
            "Remove photo metadata",
            "Hintergrundgeräusche reduzieren",
            "Verylongunbrokenwordwithmanycharacters",
        ] {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let available = width - 34.0;
                let galley = elided(
                    ui,
                    title,
                    FontId::proportional(15.0),
                    Color32::WHITE,
                    available,
                    2,
                );
                assert!(
                    galley.size().x <= available + 0.5,
                    "{title}: {:?}",
                    galley.size()
                );
                assert!(galley.rows.len() <= 2);
                assert!(galley.size().y <= 42.0);
            })
            .textures_delta
            .clear();
        }
    }
}
