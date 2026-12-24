//! Built-in Document Templates Gallery and offline Reusable Text Snippets (`snippets.json`).

use crate::doc::Document;
use eframe::egui::{self, RichText, Vec2};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// A built-in Markdown-backed document template.
pub struct DocTemplate {
    #[allow(dead_code)]
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub markdown: &'static str,
}

pub const TEMPLATES: &[DocTemplate] = &[
    DocTemplate {
        id: "meeting_notes",
        title: "Meeting Notes",
        category: "Productivity",
        description: "Agenda, attendees, discussion notes, and interactive action items.",
        markdown: "# Meeting Notes\n\n**Date:** YYYY-MM-DD · **Attendees:** \n\n## Agenda\n\n1. Review milestones\n2. Key decisions\n3. Next steps\n\n## Action Items\n\n- [ ] Follow up on action item #1\n- [ ] Share updated timeline\n",
    },
    DocTemplate {
        id: "tech_manual",
        title: "Technical Manual",
        category: "Engineering",
        description: "Structured user guide with GFM callout cards, tables, and Rust code blocks.",
        markdown: "# Product User Manual\n\n> [!NOTE]\n> Welcome to the official documentation. Edit this callout with your release highlights.\n\n## Quick Start\n\n```rust\nfn main() {\n    println!(\"Hello from Syllabary!\");\n}\n```\n\n## Keyboard Shortcuts\n\n| Action | Shortcut |\n| --- | --- |\n| Save Document | Ctrl+S |\n| Find & Replace | Ctrl+H |\n",
    },
    DocTemplate {
        id: "project_proposal",
        title: "Project Proposal",
        category: "Business",
        description: "Executive summary, objectives, timeline table, and budget overview.",
        markdown: "# Project Proposal\n\n## Executive Summary\n\nSummarize the core problem, proposed solution, and measurable impact.\n\n## Objectives\n\n- Deliver milestone 1 on schedule\n- Maintain cross-platform reliability\n\n## Timeline\n\n| Phase | Deliverable | Target |\n| --- | --- | --- |\n| Phase 1 | Architecture & Prototype | Week 2 |\n| Phase 2 | Beta Release | Week 6 |\n",
    },
    DocTemplate {
        id: "formal_letter",
        title: "Formal Letter",
        category: "Correspondence",
        description: "Clean classic business or cover letter layout.",
        markdown: "**Your Name**  \n123 Main Street  \nCity, State ZIP\n\n---\n\n**Date:** Today\n\nDear Recipient,\n\nI am writing to share an update regarding our upcoming collaboration.\n\nSincerely,\n\n**Your Name**\n",
    },
    DocTemplate {
        id: "resume",
        title: "Modern Resume",
        category: "Career",
        description: "Crisp single-page experience, skills, and education layout.",
        markdown: "# Full Name\n\nEmail · Location · Portfolio\n\n## Experience\n\n### Senior Software Engineer — Company Name\n\n- Architected high-performance native desktop tools in Rust\n- Improved rendering latency by 60%\n\n## Skills\n\n**Languages:** Rust, Python, TypeScript, C++  \n**Tools:** Git, Linux, Docker, CI/CD\n",
    },
    DocTemplate {
        id: "book_chapter",
        title: "Book Chapter",
        category: "Creative Writing",
        description: "Clean chapter heading and scene-break layout tailored for Two-Page Spread & Focus Mode.",
        markdown: "# Chapter One\n\nThe morning fog lifted slowly over the harbor as the first ferry sounded its horn.\n\n---\n\nBy noon, the streets had filled with travelers carrying leather satchels and folded maps.\n",
    },
];

/// Builds a formatted `Document` from a `DocTemplate`.
pub fn instantiate_template(t: &DocTemplate) -> Document {
    crate::markdown::from_markdown(t.markdown)
}

/// A user-defined text snippet trigger (e.g. `;sig` -> `"Best regards,\nAndrew"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSnippet {
    pub trigger: String,
    pub expansion: String,
}

pub fn default_snippets() -> Vec<TextSnippet> {
    vec![
        TextSnippet {
            trigger: ";today".into(),
            expansion: "{{DATE}}".into(),
        },
        TextSnippet {
            trigger: ";sig".into(),
            expansion: "Best regards,".into(),
        },
        TextSnippet {
            trigger: ";lorem".into(),
            expansion: "Lorem ipsum dolor sit amet, consectetur adipiscing elit.".into(),
        },
    ]
}

pub fn snippets_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Syllabary")
        .join("snippets.json")
}

pub fn load_snippets() -> Vec<TextSnippet> {
    let p = snippets_path();
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<TextSnippet>>(&s).ok())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(default_snippets)
}

pub fn save_snippets(snippets: &[TextSnippet]) {
    let p = snippets_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(snippets) {
        let _ = std::fs::write(&p, json);
    }
}

/// Resolves dynamic placeholders like `{{DATE}}` in a snippet expansion.
pub fn resolve_snippet_expansion(raw: &str) -> String {
    if raw.contains("{{DATE}}") {
        let today = chrono::Local::now().format("%B %d, %Y").to_string();
        raw.replace("{{DATE}}", &today)
    } else {
        raw.to_string()
    }
}

/// UI state for the Templates & Snippets modal.
pub struct TemplatesState {
    pub open: bool,
    pub tab: usize, // 0 = Templates, 1 = Snippets
    pub snippets: Vec<TextSnippet>,
    pub new_trigger: String,
    pub new_expansion: String,
}

impl Default for TemplatesState {
    fn default() -> Self {
        Self {
            open: false,
            tab: 0,
            snippets: load_snippets(),
            new_trigger: String::new(),
            new_expansion: String::new(),
        }
    }
}

/// Auto-sized segmented pill switcher that measures option label widths so longer tab labels
/// never overlap or clip, even when built against older ModernRust snapshots.
pub fn wide_segmented_pill(
    ui: &mut egui::Ui,
    mr: &modernrust::ThemePalette,
    id_salt: &str,
    options: &[&str],
    selected: &mut usize,
) -> bool {
    if options.is_empty() {
        return false;
    }
    let count = options.len();
    let font_id = egui::FontId::proportional(12.0);
    let max_lbl_w = ui.fonts_mut(|f| {
        options
            .iter()
            .map(|lbl| f.layout_no_wrap((*lbl).to_string(), font_id.clone(), mr.fg).size().x)
            .fold(0.0_f32, f32::max)
    });
    let seg_w = (max_lbl_w + 24.0).ceil().max(64.0);
    let total_w = seg_w * count as f32;
    let h = 28.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, h), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }

    ui.painter().rect_filled(rect, egui::CornerRadius::same(14), mr.surface_alt);
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(14),
        egui::Stroke::new(1.0, mr.border),
        egui::StrokeKind::Inside,
    );

    let anim_id = ui.scope_id().with(("wide_seg_pill", id_salt));
    let target_x = (*selected).min(count - 1) as f32 * seg_w;
    let cur_x = ui.ctx().animate_value_with_time(anim_id, target_x, 0.14);

    let thumb = egui::Rect::from_min_size(
        egui::pos2(rect.min.x + cur_x + 2.0, rect.min.y + 2.0),
        Vec2::new(seg_w - 4.0, h - 4.0),
    );
    ui.painter().rect_filled(thumb, egui::CornerRadius::same(12), mr.primary);

    let mut changed = false;
    for (idx, lbl) in options.iter().enumerate() {
        let sr = egui::Rect::from_min_size(
            egui::pos2(rect.min.x + idx as f32 * seg_w, rect.min.y),
            Vec2::new(seg_w, h),
        );
        let resp = ui.interact(sr, anim_id.with(idx), egui::Sense::click());
        let active = *selected == idx;
        let fg = if active {
            mr.role_text(modernrust::Role::Primary)
        } else if resp.hovered() {
            mr.fg
        } else {
            mr.fg_muted
        };
        ui.painter().text(sr.center(), egui::Align2::CENTER_CENTER, *lbl, font_id.clone(), fg);
        if resp.clicked() && !active {
            *selected = idx;
            changed = true;
        }
    }
    changed
}

/// Renders the ModernUI Templates Gallery & Snippets Manager modal.
/// Returns `Some(&'static DocTemplate)` when the user clicks a template to create a new tab.
pub fn show_window(
    ctx: &egui::Context,
    mr: &modernrust::ThemePalette,
    state: &mut TemplatesState,
) -> Option<&'static DocTemplate> {
    if !state.open {
        return None;
    }
    let mut picked: Option<&'static DocTemplate> = None;
    let mut keep_open = true;

    egui::Window::new("Templates Gallery & Text Snippets")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(true)
        .default_size(Vec2::new(680.0, 560.0))
        .min_size(Vec2::new(620.0, 480.0))
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_min_size(Vec2::new(600.0, 450.0));
            wide_segmented_pill(ui, mr, "tpl_snip_tabs", &["Templates Gallery", "Text Snippets"], &mut state.tab);
            ui.add_space(10.0);

            if state.tab == 0 {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for tpl in TEMPLATES {
                        egui::Frame::new()
                            .fill(mr.surface)
                            .stroke(egui::Stroke::new(1.0, mr.border))
                            .corner_radius(8.0)
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(tpl.title).strong().size(13.5).color(mr.fg));
                                            modernrust::chip(ui, mr, tpl.category, true);
                                        });
                                        ui.label(RichText::new(tpl.description).size(11.5).color(mr.fg_muted));
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if modernrust::modern_button(
                                            ui,
                                            mr,
                                            "Use Template",
                                            modernrust::Role::Primary,
                                            modernrust::ButtonVariant::Filled,
                                            Some(modernrust::Icon::Plus),
                                        )
                                        .clicked()
                                        {
                                            picked = Some(tpl);
                                        }
                                    });
                                });
                            });
                        ui.add_space(6.0);
                    }
                });
            } else {
                ui.label(
                    RichText::new("Type any trigger (e.g. ;today or ;sig) followed by Space in the editor to auto-expand it.")
                        .size(11.5)
                        .color(mr.fg_muted),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut state.new_trigger).hint_text(";trigger").desired_width(120.0));
                    ui.add(egui::TextEdit::singleline(&mut state.new_expansion).hint_text("Expanded text…").desired_width(400.0));
                    if modernrust::modern_button(
                        ui,
                        mr,
                        "Add",
                        modernrust::Role::Primary,
                        modernrust::ButtonVariant::Filled,
                        Some(modernrust::Icon::Plus),
                    )
                    .clicked()
                    {
                        let trig = state.new_trigger.trim().to_string();
                        let exp = state.new_expansion.trim().to_string();
                        if !trig.is_empty() && !exp.is_empty() {
                            state.snippets.retain(|s| s.trigger != trig);
                            state.snippets.push(TextSnippet { trigger: trig, expansion: exp });
                            save_snippets(&state.snippets);
                            state.new_trigger.clear();
                            state.new_expansion.clear();
                        }
                    }
                });
                ui.add_space(8.0);
                ui.separator();
                let mut remove_idx: Option<usize> = None;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for (idx, sn) in state.snippets.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&sn.trigger).monospace().strong().color(mr.fg));
                            ui.label(RichText::new("→").color(mr.fg_muted));
                            ui.label(RichText::new(&sn.expansion).color(mr.fg));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("✕").on_hover_text("Delete snippet").clicked() {
                                    remove_idx = Some(idx);
                                }
                            });
                        });
                        ui.separator();
                    }
                });
                if let Some(ri) = remove_idx {
                    state.snippets.remove(ri);
                    save_snippets(&state.snippets);
                }
            }
        });

    if !keep_open || picked.is_some() {
        state.open = false;
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_instantiate_and_snippets_resolve_date() {
        for tpl in TEMPLATES {
            let doc = instantiate_template(tpl);
            assert!(!doc.paras.is_empty(), "template {} should not be empty", tpl.id);
        }
        let expanded = resolve_snippet_expansion("Signed on {{DATE}}");
        assert!(!expanded.contains("{{DATE}}"));
        assert!(expanded.starts_with("Signed on "));
    }
}
