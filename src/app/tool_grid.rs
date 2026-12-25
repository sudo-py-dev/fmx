//! The cards to choose a tool from.
use super::*;

/// "Supported: MP4, MKV, …" for the drop zone.
pub(super) fn formats_line(kind: InputKind) -> String {
    let exts = kind.extensions();
    if exts.is_empty() {
        return String::new();
    }
    let mut list = exts
        .iter()
        .take(SHOWN_EXTENSIONS)
        .map(|e| e.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(", ");
    if exts.len() > SHOWN_EXTENSIONS {
        list.push_str(", …");
    }
    trf("drop.formats", &[("list", &list)])
}

/// Each category retains its position. Search and Favorites keep the same
/// position even when an opened tool belongs to a different category.
pub(super) fn browse_scroll_id(category: Category, favorites: bool, searching: bool) -> Id {
    Id::unique((
        "tool_cards",
        (!searching && !favorites).then_some(category),
        !searching && favorites,
        searching,
    ))
}

/// Matches every query word anywhere in the tool's searchable details.
pub(super) fn tool_matches_search(tool: Tool, terms: &[String]) -> bool {
    let searchable = format!(
        "{} {} {} {} {}",
        tool.label(),
        tool.description(),
        tool.category().label(),
        tool.group_label(),
        card_detail(tool)
    )
    .to_lowercase();
    terms.iter().all(|term| searchable.contains(term))
}

/// The second line on a tool card: the file extension or a device's screen box.
/// Empty when it would only repeat the name, as ".mp4" under "MP4" or
/// "MP4 (H.265)" does; ".jxl" under "JPEG XL" stays.
pub(super) fn card_detail(tool: Tool) -> String {
    let ext = match tool {
        Tool::ToVideo(f) => f.ext(),
        Tool::ToAudio(f) => f.ext(),
        Tool::ToImage(f) => f.ext(),
        _ => "",
    };
    if !ext.is_empty() {
        let first_word = tool.label().split_whitespace().next().unwrap_or_default();
        return if first_word.eq_ignore_ascii_case(ext) {
            String::new()
        } else {
            format!(".{ext}")
        };
    }
    match tool {
        Tool::ToDevice(d) => {
            let p = d.profile();
            format!("{}×{} · H.264", p.max_width, p.max_height)
        }
        _ => String::new(),
    }
}

/// Where a card's ⋮ button goes: at its end edge, on top of the card.
pub(super) fn card_actions(ui: &mut egui::Ui, card: egui::Rect, id: &str) -> egui::Ui {
    const SIDE: f32 = 28.0;
    let x = dir::mirror_x(card, card.right() - 10.0 - SIDE, SIDE);
    let rect = egui::Rect::from_min_size(egui::pos2(x, card.top() + 10.0), egui::Vec2::splat(SIDE));
    ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(dir::leading(Align::Center)),
    )
}

/// A card's ⋮ menu, opening under the button and lined up with its end edge
/// so it stays over its own card.
pub(super) fn card_menu(button: &egui::Response) -> egui::Popup<'_> {
    let align = if dir::is_rtl() {
        egui::RectAlign::BOTTOM_START
    } else {
        egui::RectAlign::BOTTOM_END
    };
    egui::Popup::menu(button).align(align)
}

impl FmxApp {
    /// Favorite and desktop shortcut actions shared by every tool card and editor.
    pub(super) fn tool_menu(
        &mut self,
        ui: &mut egui::Ui,
        tool: Tool,
        card: Option<egui::Rect>,
    ) -> bool {
        let more = widgets::actions_button(ui, tr("shortcut.actions"), card);
        let popup = card_menu(&more).show(|ui| {
            dir::menu(ui, |ui| {
                let favorite = self.settings.favorite_tools.contains(&tool);
                if ui
                    .button(icons::label(
                        icons::STAR,
                        tr(if favorite {
                            "favorites.remove"
                        } else {
                            "favorites.add"
                        }),
                    ))
                    .clicked()
                {
                    self.settings.toggle_favorite(tool);
                    if self.settings.favorite_tools.is_empty() && self.settings.presets.is_empty() {
                        self.show_favorites = false;
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.shortcut_result.is_none(),
                        egui::Button::new(icons::label(icons::DESKTOP, tr("shortcut.create"))),
                    )
                    .clicked()
                {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.shortcut_result = Some(rx);
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::shortcut::create(tool));
                        ctx.request_repaint();
                    });
                    ui.close();
                }
            })
        });
        more.clicked() || popup.is_some()
    }

    /// Opens a category, leaving the editor and favorites view and clearing the search.
    pub(super) fn open_category(&mut self, category: Category) {
        self.show_favorites = false;
        self.category = category;
        self.in_editor = false;
        self.search.clear();
    }

    /// Page title stays above the independently scrolling tool cards.
    pub(super) fn tool_grid_header(&self, ui: &mut egui::Ui) {
        let searching = !self.search.trim().is_empty();
        ui.horizontal(|ui| {
            if searching {
                ui.label(RichText::new(tr("grid.results")).heading().strong());
            } else if self.show_favorites {
                widgets::icon_tile(
                    ui,
                    art::Art {
                        glyph: icons::STAR,
                        hue: art::hue::AMBER,
                    },
                    32.0,
                    true,
                );
                ui.label(RichText::new(tr("favorites.title")).heading().strong());
            } else {
                widgets::icon_tile(ui, art::category(self.category), 32.0, true);
                ui.add_space(4.0);
                ui.label(RichText::new(self.category.label()).heading().strong());
            }
        });
        if !searching && !self.show_favorites {
            ui.add_space(2.0);
            ui.add(
                Label::new(
                    RichText::new(self.category.description()).color(theme::palette(ui).text_weak),
                )
                .wrap(),
            );
        }
        ui.add_space(10.0);
    }

    pub(super) fn tool_grid(&mut self, ui: &mut egui::Ui) {
        let searching = !self.search.trim().is_empty();
        let terms: Vec<_> = self
            .search
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let tools: Vec<_> = if searching {
            Category::ALL
                .into_iter()
                .flat_map(Category::tools)
                .filter(|tool| tool_matches_search(*tool, &terms))
                .collect()
        } else if self.show_favorites {
            self.settings.favorite_tools.clone()
        } else {
            self.category.tools()
        };
        let favorites = self.show_favorites && !searching;
        if tools.is_empty() && !(favorites && !self.settings.presets.is_empty()) {
            widgets::empty_state(
                ui,
                if self.show_favorites && !searching {
                    icons::STAR
                } else {
                    icons::MAGNIFYING_GLASS
                },
                tr(if self.show_favorites && !searching {
                    "favorites.empty"
                } else {
                    "grid.no_results"
                }),
                160.0,
            );
            return;
        }
        if self.toolbox.get(External::Ffmpeg).is_none()
            && tools
                .iter()
                .any(|tool| tool.requires().contains(&External::Ffmpeg))
        {
            widgets::chip(
                ui,
                icons::WARNING,
                &trf(
                    "availability.missing",
                    &[("program", &External::Ffmpeg.name())],
                ),
                theme::palette(ui).warning,
            );
            ui.add_space(12.0);
        }
        if searching {
            // Category headings make results from the whole app easy to distinguish.
            for category in Category::ALL {
                let matches: Vec<_> = tools
                    .iter()
                    .copied()
                    .filter(|tool| tool.category() == category)
                    .collect();
                if matches.is_empty() {
                    continue;
                }
                ui.push_id(("search_category", category), |ui| {
                    group_title(ui, category.label());
                    ui.add_space(8.0);
                    self.tool_cards(ui, &matches, false);
                });
                ui.add_space(20.0);
            }
        } else if self.show_favorites {
            if !self.settings.presets.is_empty() {
                group_title(ui, tr("preset.title"));
                ui.add_space(8.0);
                self.preset_cards(ui);
                if !tools.is_empty() {
                    ui.add_space(20.0);
                    group_title(ui, tr("favorites.tools"));
                    ui.add_space(8.0);
                }
            }
            self.tool_cards(ui, &tools, true);
        } else {
            for group in self.category.groups() {
                ui.push_id((self.category, group.key), |ui| {
                    if group.secondary {
                        widgets::collapsible_section(
                            ui,
                            "more_formats",
                            None,
                            group.label(),
                            None,
                            |ui| {
                                ui.add_space(8.0);
                                self.tool_cards(ui, &group.tools, false);
                            },
                        );
                    } else {
                        group_title(ui, group.label());
                        ui.add_space(8.0);
                        self.tool_cards(ui, &group.tools, false);
                    }
                });
                ui.add_space(20.0);
            }
        }
    }

    pub(super) fn tool_cards(&mut self, ui: &mut egui::Ui, tools: &[Tool], show_category: bool) {
        let card_width = widgets::card_width(ui);
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = widgets::CARD_GAP;
            for &tool in tools {
                widgets::tool_card_cell(ui, card_width, |ui| {
                    ui.push_id(tool, |ui| {
                        let reason = self.unavailable_reason(tool);
                        let subtitle = if show_category {
                            tool.category().label().to_owned()
                        } else {
                            card_detail(tool)
                        };
                        let hover = match &reason {
                            Some(r) => format!("{}\n\n{} {r}", tool.description(), icons::WARNING),
                            None => tool.description().to_owned(),
                        };
                        let card = widgets::tool_card(
                            ui,
                            card_width,
                            art::tool(tool),
                            tool.label(),
                            &subtitle,
                            reason.is_some(),
                        )
                        .on_hover_text(hover);
                        let mut actions = card_actions(ui, card.rect, "tool_actions");
                        let menu_clicked = self.tool_menu(&mut actions, tool, Some(card.rect));
                        if card.clicked() && !menu_clicked {
                            picked = Some(tool);
                        }
                    })
                });
            }
        });
        if let Some(tool) = picked {
            self.select_tool(tool);
        }
    }

    pub(super) fn browse_label(&self) -> &'static str {
        if !self.search.trim().is_empty() {
            tr("grid.results")
        } else if self.show_favorites {
            tr("favorites.title")
        } else {
            self.category.label()
        }
    }
}
