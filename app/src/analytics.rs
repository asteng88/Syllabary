//! Writing analytics, Flesch-Kincaid readability scoring, and session word-goal tracking.

use crate::doc::Document;
use eframe::egui::{self, RichText, Vec2};

/// Computed writing metrics for a document.
#[derive(Clone, Debug, Default)]
pub struct WritingStats {
    pub words: usize,
    pub chars: usize,
    pub sentences: usize,
    pub paragraphs: usize,
    pub syllables: usize,
    pub reading_mins: f32,
    pub speaking_mins: f32,
    pub avg_sentence_words: f32,
    pub flesch_reading_ease: f32,
    pub flesch_kincaid_grade: f32,
    pub long_sentences: Vec<(usize, usize, String)>, // (para_idx, word_count, preview)
}

impl WritingStats {
    pub fn reading_ease_label(&self) -> &'static str {
        if self.words == 0 {
            return "—";
        }
        match self.flesch_reading_ease as i32 {
            90..=i32::MAX => "Very Easy (5th grade)",
            80..=89 => "Easy (6th grade)",
            70..=79 => "Fairly Easy (7th grade)",
            60..=69 => "Standard (8th–9th grade)",
            50..=59 => "Fairly Difficult (10th–12th)",
            30..=49 => "Difficult (College)",
            _ => "Very Difficult (Graduate)",
        }
    }
}

/// Estimates English syllable count for a word.
pub fn count_syllables(word: &str) -> usize {
    let letters: Vec<char> = word
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if letters.is_empty() {
        return 0;
    }
    if letters.len() <= 3 {
        return 1;
    }
    let is_vowel = |c: char| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
    let mut count = 0usize;
    let mut prev_v = false;
    for &c in &letters {
        let v = is_vowel(c);
        if v && !prev_v {
            count += 1;
        }
        prev_v = v;
    }
    if letters.last() == Some(&'e') && count > 1 && !letters.ends_with(&['l', 'e']) {
        count -= 1;
    }
    count.max(1)
}

/// Analyzes a `Document` into complete readability, timing, and sentence-length metrics.
pub fn analyze(doc: &Document) -> WritingStats {
    let mut stats = WritingStats::default();
    for (pi, para) in doc.paras.iter().enumerate() {
        let s = para.string();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            continue;
        }
        stats.paragraphs += 1;
        stats.chars += trimmed.chars().count();

        // Split into rough sentences on `.`, `!`, `?`
        for seg in trimmed.split(['.', '!', '?']) {
            let seg_trim = seg.trim();
            if seg_trim.is_empty() {
                continue;
            }
            let mut seg_words = 0usize;
            for w in seg_trim.split_whitespace() {
                if w.chars().any(|c| c.is_alphanumeric()) {
                    seg_words += 1;
                    stats.words += 1;
                    stats.syllables += count_syllables(w);
                }
            }
            if seg_words > 0 {
                stats.sentences += 1;
                if seg_words > 30 && stats.long_sentences.len() < 12 {
                    let preview: String = seg_trim.chars().take(72).collect();
                    stats.long_sentences.push((pi, seg_words, preview));
                }
            }
        }
    }

    if stats.words > 0 {
        let sents = stats.sentences.max(1) as f32;
        let w = stats.words as f32;
        let syl = stats.syllables.max(stats.words) as f32;
        stats.reading_mins = w / 238.0;
        stats.speaking_mins = w / 130.0;
        stats.avg_sentence_words = w / sents;
        stats.flesch_reading_ease = (206.835 - 1.015 * (w / sents) - 84.6 * (syl / w)).clamp(0.0, 100.0);
        stats.flesch_kincaid_grade = (0.39 * (w / sents) + 11.8 * (syl / w) - 15.59).max(0.0);
    }
    stats
}

/// UI state for the Writing Analytics & Word Goal modal.
#[derive(Default)]
pub struct AnalyticsState {
    pub open: bool,
    pub goal_reached_toasted: bool,
}

/// Renders the ModernUI Writing Analytics & Word Goal window. Returns `Some(para_idx)` if the user clicks a long sentence to jump to it.
pub fn show_window(
    ctx: &egui::Context,
    mr: &modernrust::ThemePalette,
    state: &mut AnalyticsState,
    doc: &Document,
    word_goal: &mut u32,
) -> Option<usize> {
    if !state.open {
        return None;
    }
    let mut jump_para: Option<usize> = None;
    let mut keep_open = true;
    let stats = analyze(doc);

    egui::Window::new("Writing Analytics & Word Goal")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(true)
        .default_size(Vec2::new(520.0, 420.0))
        .min_size(Vec2::new(480.0, 360.0))
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_min_size(Vec2::new(460.0, 330.0));
            modernrust::section_card(ui, mr, Some("Readability & Timing"), |ui| {
                egui::Grid::new("analytics_grid").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                    ui.label(RichText::new("Words / Characters").color(mr.fg_muted));
                    ui.label(RichText::new(format!("{} words · {} chars", stats.words, stats.chars)).strong().color(mr.fg));
                    ui.end_row();

                    ui.label(RichText::new("Paragraphs / Sentences").color(mr.fg_muted));
                    ui.label(RichText::new(format!("{} paras · {} sentences", stats.paragraphs, stats.sentences)).strong().color(mr.fg));
                    ui.end_row();

                    ui.label(RichText::new("Estimated Reading Time").color(mr.fg_muted));
                    ui.label(RichText::new(format!("{:.1} min (238 wpm)", stats.reading_mins)).strong().color(mr.fg));
                    ui.end_row();

                    ui.label(RichText::new("Estimated Speaking Time").color(mr.fg_muted));
                    ui.label(RichText::new(format!("{:.1} min (130 wpm)", stats.speaking_mins)).strong().color(mr.fg));
                    ui.end_row();

                    ui.label(RichText::new("Flesch Reading Ease").color(mr.fg_muted));
                    ui.label(
                        RichText::new(format!("{:.1} — {}", stats.flesch_reading_ease, stats.reading_ease_label()))
                            .strong()
                            .color(mr.fg),
                    );
                    ui.end_row();

                    ui.label(RichText::new("Flesch-Kincaid Grade").color(mr.fg_muted));
                    ui.label(RichText::new(format!("Grade {:.1}", stats.flesch_kincaid_grade)).strong().color(mr.fg));
                    ui.end_row();

                    ui.label(RichText::new("Avg Sentence Length").color(mr.fg_muted));
                    ui.label(RichText::new(format!("{:.1} words", stats.avg_sentence_words)).strong().color(mr.fg));
                    ui.end_row();
                });
            });

            ui.add_space(8.0);
            modernrust::section_card(ui, mr, Some("Session Word Goal"), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Target words (0 = off):").color(mr.fg));
                    ui.add(egui::DragValue::new(word_goal).range(0..=100_000).speed(50));
                    for preset in [500u32, 1000, 2500] {
                        if ui.small_button(format!("{preset}")).clicked() {
                            *word_goal = preset;
                            state.goal_reached_toasted = false;
                        }
                    }
                });
                if *word_goal > 0 {
                    ui.add_space(6.0);
                    let pct = (stats.words as f32 / *word_goal as f32).clamp(0.0, 1.0);
                    let role = if pct >= 1.0 { modernrust::Role::Success } else { modernrust::Role::Primary };
                    modernrust::progress_bar(ui, mr, pct, role, true);
                }
            });

            if !stats.long_sentences.is_empty() {
                ui.add_space(8.0);
                modernrust::section_card(ui, mr, Some("Long Sentences (> 30 words)"), |ui| {
                    egui::ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                        for (pi, wc, preview) in &stats.long_sentences {
                            if ui
                                .selectable_label(false, format!("[{wc}w] {preview}…"))
                                .on_hover_text("Click to jump to this paragraph")
                                .clicked()
                            {
                                jump_para = Some(*pi);
                            }
                        }
                    });
                });
            }
        });

    if !keep_open {
        state.open = false;
    }
    jump_para
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{CharStyle, Pos};

    #[test]
    fn analytics_computes_readability_and_detects_long_sentences() {
        assert_eq!(count_syllables("cat"), 1);
        assert_eq!(count_syllables("document"), 3);

        let mut doc = Document::default();
        doc.insert_text(
            Pos::new(0, 0),
            "The quick brown fox jumps over the lazy dog. This is a very simple sentence.",
            CharStyle::default(),
        );
        let st = analyze(&doc);
        assert_eq!(st.words, 15);
        assert_eq!(st.sentences, 2);
        assert!(st.flesch_reading_ease > 60.0);
        assert!(st.long_sentences.is_empty());

        // Add a 35-word sentence
        doc.split(Pos::new(0, doc.paras[0].len()));
        doc.insert_text(Pos::new(1, 0), &"word ".repeat(35), CharStyle::default());
        let st2 = analyze(&doc);
        assert_eq!(st2.long_sentences.len(), 1);
        assert_eq!(st2.long_sentences[0].0, 1);
    }
}
