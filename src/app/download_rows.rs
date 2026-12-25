//! Settings of the downloader.
use super::*;

/// The video downloader's options. `best` is the link's tallest picture, if known.
pub(super) fn download_rows(
    ui: &mut egui::Ui,
    d: &mut options::DownloadOptions,
    best: Option<u32>,
) {
    row(ui, tr("option.download_kind"), |ui| {
        combo(ui, "download_kind", &mut d.kind, &DownloadKind::ALL, |k| {
            k.label().to_owned()
        });
    });
    if d.kind == DownloadKind::Video {
        let hint = best.map_or_else(
            || tr("download.quality_hint").to_owned(),
            |h| trf("download.quality_hint_best", &[("height", &h)]),
        );
        row_hint(ui, tr("option.quality"), &hint, |ui| {
            // Only heights the link offers, once it is known.
            if let (Some(h), Some(best)) = (d.max_height, best)
                && h > best
            {
                d.max_height = None;
            }
            let mut choices: Vec<Option<u32>> = vec![None];
            choices.extend(
                options::DOWNLOAD_HEIGHTS
                    .into_iter()
                    .filter(|&h| best.is_none_or(|best| h <= best))
                    .map(Some),
            );
            combo(
                ui,
                "download_height",
                &mut d.max_height,
                &choices,
                |h| match h {
                    None => tr("download.best").to_owned(),
                    Some(h) => height_label(h),
                },
            );
        });
        let format_hint = match d.container {
            options::DownloadContainer::Mp4 => tr("download.container_mp4_hint"),
            options::DownloadContainer::Mkv => tr("download.container_mkv_hint"),
            options::DownloadContainer::Webm => tr("download.container_webm_hint"),
        };
        row_hint(ui, tr("option.output_format"), format_hint, |ui| {
            let choices = options::DownloadContainer::ALL.map(|c| (c, c.label()));
            widgets::segmented(ui, &mut d.container, &choices);
        });
    } else if d.kind == DownloadKind::Audio {
        row(ui, tr("option.output_format"), |ui| {
            combo(
                ui,
                "download_audio",
                &mut d.audio_format,
                &options::DownloadAudio::ALL,
                |a| a.label().to_owned(),
            );
        });
    }
    row_hint(
        ui,
        tr("download.playlist"),
        tr("download.playlist_hint"),
        |ui| {
            widgets::switch(ui, &mut d.playlist);
        },
    );
    if d.kind == DownloadKind::Video || d.kind == DownloadKind::Subtitles {
        row(
            ui,
            tr(if d.kind == DownloadKind::Subtitles {
                "download.subtitles_label"
            } else {
                "download.subtitles"
            }),
            |ui| {
                if d.kind == DownloadKind::Video {
                    widgets::switch(ui, &mut d.subtitles);
                }
                if d.subtitles || d.save_subtitles || d.kind == DownloadKind::Subtitles {
                    ui.add(
                        TextEdit::singleline(&mut d.subtitle_langs)
                            .hint_text("en")
                            .char_limit(options::MAX_SUBTITLE_LANGS_LEN)
                            .desired_width(90.0),
                    )
                    .on_hover_text(tr("download.subtitle_langs_hint"));
                }
            },
        );
    }
    let media = matches!(d.kind, DownloadKind::Video | DownloadKind::Audio);
    if media {
        let cover = download::supports_cover(d);
        row(ui, tr("download.cover"), |ui| {
            ui.add_enabled_ui(cover, |ui| widgets::switch(ui, &mut d.embed_thumbnail))
                .response
                .on_disabled_hover_text(tr("download.cover_unsupported"));
        });
        switch_row(ui, tr("download.metadata"), &mut d.embed_metadata);
    }
    row_hint(
        ui,
        tr("download.speed_label"),
        tr("download.speed_hint"),
        |ui| {
            optional_number(
                ui,
                &mut d.rate_limit_kbps,
                2000,
                50..=options::MAX_RATE_LIMIT_KBPS,
                " KB/s",
                tr("download.unlimited"),
            );
        },
    );
    widgets::collapsible_section(
        ui,
        "download_advanced",
        None,
        tr("download.advanced"),
        None,
        |ui| {
            if d.playlist {
                row_hint(
                    ui,
                    tr("download.playlist_items"),
                    tr("download.playlist_items_hint"),
                    |ui| {
                        ui.add(
                            TextEdit::singleline(&mut d.playlist_items)
                                .hint_text("1:5,8,10")
                                .char_limit(256)
                                .desired_width(150.0),
                        );
                    },
                );
            }
            if media {
                switch_row(ui, tr("download.clip"), &mut d.clip);
                if d.clip {
                    row(ui, tr("download.clip_start"), |ui| {
                        ui.add(
                            DragValue::new(&mut d.start_seconds)
                                .range(0..=604800)
                                .suffix(" s"),
                        );
                    });
                    row(ui, tr("download.clip_end"), |ui| {
                        optional_number(
                            ui,
                            &mut d.end_seconds,
                            d.start_seconds.saturating_add(60),
                            1..=604800,
                            " s",
                            tr("download.to_end"),
                        );
                    });
                }
                switch_row(ui, tr("download.split_chapters"), &mut d.split_chapters);
                row_hint(
                    ui,
                    tr("download.remove_sponsors"),
                    tr("download.sponsor_hint"),
                    |ui| {
                        widgets::switch(ui, &mut d.remove_sponsors);
                    },
                );
                row_hint(
                    ui,
                    tr("download.remember"),
                    tr("download.remember_hint"),
                    |ui| {
                        widgets::switch(ui, &mut d.remember_downloads);
                    },
                );
                row_hint(
                    ui,
                    tr("download.live_start"),
                    tr("download.live_hint"),
                    |ui| {
                        widgets::switch(ui, &mut d.live_from_start);
                    },
                );
            }
            if media || d.kind == DownloadKind::Subtitles {
                if media {
                    switch_row(ui, tr("download.save_subtitles"), &mut d.save_subtitles);
                }
                if d.save_subtitles && d.kind == DownloadKind::Audio {
                    row(ui, tr("download.subtitles_label"), |ui| {
                        ui.add(
                            TextEdit::singleline(&mut d.subtitle_langs)
                                .char_limit(options::MAX_SUBTITLE_LANGS_LEN)
                                .desired_width(100.0),
                        );
                    });
                }
                ui.add_enabled_ui(
                    (d.kind == DownloadKind::Video && d.subtitles)
                        || d.save_subtitles
                        || d.kind == DownloadKind::Subtitles,
                    |ui| {
                        switch_row(ui, tr("download.auto_subtitles"), &mut d.auto_subtitles);
                    },
                );
            }
            if media {
                switch_row(ui, tr("download.save_thumbnail"), &mut d.save_thumbnail);
                switch_row(ui, tr("download.save_info"), &mut d.save_info_json);
                switch_row(ui, tr("download.save_description"), &mut d.save_description);
            }
            row_hint(
                ui,
                tr("download.fragments"),
                tr("download.fragments_hint"),
                |ui| {
                    ui.add(DragValue::new(&mut d.concurrent_fragments).range(1..=16));
                },
            );
            row(ui, tr("download.retries"), |ui| {
                ui.add(DragValue::new(&mut d.retries).range(0..=100));
            });
            row_hint(
                ui,
                tr("download.cookies"),
                tr("download.cookies_hint"),
                |ui| {
                    ui.add(
                        TextEdit::singleline(&mut d.cookies_file)
                            .char_limit(4096)
                            .desired_width(140.0),
                    );
                    let browse = widgets::button(
                        ui,
                        Some(icons::FOLDER_OPEN),
                        tr("action.browse"),
                        Kind::Secondary,
                        Size::Small,
                    )
                    .clicked();
                    if let Some(path) = choose_file(ui, "cookies", browse, &[]) {
                        d.cookies_file = path.to_string_lossy().into_owned();
                    }
                },
            );
        },
    );
}

/// `1080p (Full HD)` and the like.
pub(super) fn height_label(height: u32) -> String {
    let name = match height {
        4320 => " (8K)",
        2160 => " (4K)",
        1440 => " (2K)",
        1080 => " (Full HD)",
        720 => " (HD)",
        _ => "",
    };
    format!("{height}p{name}")
}
