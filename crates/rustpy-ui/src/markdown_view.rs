//! Markdown preview rendering (pulldown-cmark events → egui widgets).

use egui::{Color32, FontId, RichText, Stroke, Vec2};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::theme::UiTheme;

#[derive(Default)]
struct Inline {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    link: Option<String>,
}

struct Block {
    job: egui::text::LayoutJob,
    has_text: bool,
}

fn new_block() -> Block {
    Block {
        job: egui::text::LayoutJob::default(),
        has_text: false,
    }
}

pub fn render_markdown(ui: &mut egui::Ui, theme: &UiTheme, text: &str, base_size: f32) {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(text, opts);
    let code_bg = if theme.dark {
        Color32::from_rgb(0x2B, 0x2D, 0x30)
    } else {
        Color32::from_rgb(0xF0, 0xF0, 0xF0)
    };
    let link_color = theme.accent;
    let mut inline = Inline::default();
    let mut block = new_block();
    let mut heading: Option<HeadingLevel> = None;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut in_code_block: Option<String> = None;
    let mut code_text = String::new();
    let mut quote_depth = 0usize;
    let mut table: Option<(Vec<Vec<String>>, Vec<String>, bool)> = None; // rows, current row cells, in header
    let mut cell_text = String::new();
    let mut pending_item_prefix: Option<String> = None;

    let flush = |ui: &mut egui::Ui, block: &mut Block, quote_depth: usize| {
        if block.has_text {
            let job = std::mem::take(&mut block.job);
            if quote_depth > 0 {
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    let (r, _) = ui.allocate_exact_size(Vec2::new(3.0, 18.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 1.0, theme.text_dim);
                    ui.add_space(6.0);
                    ui.label(job);
                });
            } else {
                ui.label(job);
            }
            ui.add_space(4.0);
        }
        block.has_text = false;
    };

    for ev in parser {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    flush(ui, &mut block, quote_depth);
                    heading = Some(level);
                    ui.add_space(6.0);
                }
                Tag::BlockQuote(_) => {
                    flush(ui, &mut block, quote_depth);
                    quote_depth += 1;
                }
                Tag::CodeBlock(kind) => {
                    flush(ui, &mut block, quote_depth);
                    in_code_block = Some(match kind {
                        CodeBlockKind::Fenced(lang) => lang.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    });
                    code_text.clear();
                }
                Tag::List(start) => {
                    flush(ui, &mut block, quote_depth);
                    list_stack.push(start);
                }
                Tag::Item => {
                    flush(ui, &mut block, quote_depth);
                    let depth = list_stack.len().max(1);
                    let prefix = match list_stack.last_mut() {
                        Some(Some(n)) => {
                            let s = format!("{n}. ");
                            *n += 1;
                            s
                        }
                        _ => "• ".to_string(),
                    };
                    pending_item_prefix = Some(format!("{}{}", "    ".repeat(depth - 1), prefix));
                }
                Tag::Emphasis => inline.italic = true,
                Tag::Strong => inline.bold = true,
                Tag::Strikethrough => inline.strike = true,
                Tag::Link { dest_url, .. } => inline.link = Some(dest_url.to_string()),
                Tag::Image { dest_url, .. } => {
                    append(
                        &mut block,
                        &format!("[image: {dest_url}]"),
                        &inline,
                        heading,
                        base_size,
                        theme,
                        code_bg,
                        link_color,
                    );
                }
                Tag::Table(_) => {
                    flush(ui, &mut block, quote_depth);
                    table = Some((Vec::new(), Vec::new(), false));
                }
                Tag::TableHead => {
                    if let Some(t) = &mut table {
                        t.2 = true;
                    }
                }
                Tag::TableRow => {}
                Tag::TableCell => cell_text.clear(),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => flush(ui, &mut block, quote_depth),
                TagEnd::Heading(_) => {
                    flush(ui, &mut block, quote_depth);
                    heading = None;
                    ui.add_space(2.0);
                }
                TagEnd::BlockQuote(_) => {
                    flush(ui, &mut block, quote_depth);
                    quote_depth = quote_depth.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    let lang = in_code_block.take().unwrap_or_default();
                    egui::Frame::new()
                        .fill(code_bg)
                        .inner_margin(egui::Margin::same(8))
                        .corner_radius(4)
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if !lang.is_empty() {
                                ui.label(RichText::new(&lang).color(theme.text_dim).small());
                            }
                            ui.label(
                                RichText::new(code_text.trim_end_matches('\n'))
                                    .font(FontId::monospace(base_size))
                                    .color(theme.text),
                            );
                        });
                    ui.add_space(6.0);
                }
                TagEnd::List(_) => {
                    flush(ui, &mut block, quote_depth);
                    list_stack.pop();
                    if list_stack.is_empty() {
                        ui.add_space(4.0);
                    }
                }
                TagEnd::Item => flush(ui, &mut block, quote_depth),
                TagEnd::Emphasis => inline.italic = false,
                TagEnd::Strong => inline.bold = false,
                TagEnd::Strikethrough => inline.strike = false,
                TagEnd::Link => inline.link = None,
                TagEnd::TableCell => {
                    if let Some(t) = &mut table {
                        t.1.push(std::mem::take(&mut cell_text));
                    }
                }
                TagEnd::TableRow | TagEnd::TableHead => {
                    if let Some(t) = &mut table {
                        let row = std::mem::take(&mut t.1);
                        t.0.push(row);
                        t.2 = false;
                    }
                }
                TagEnd::Table => {
                    if let Some((rows, _, _)) = table.take() {
                        egui::Grid::new(ui.next_auto_id())
                            .striped(true)
                            .spacing([16.0, 4.0])
                            .show(ui, |ui| {
                                for (i, row) in rows.iter().enumerate() {
                                    for cell in row {
                                        let t = RichText::new(cell).size(base_size);
                                        ui.label(if i == 0 { t.strong() } else { t });
                                    }
                                    ui.end_row();
                                }
                            });
                        ui.add_space(6.0);
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                if in_code_block.is_some() {
                    code_text.push_str(&t);
                } else if table.is_some() {
                    cell_text.push_str(&t);
                } else {
                    if let Some(prefix) = pending_item_prefix.take() {
                        append(
                            &mut block,
                            &prefix,
                            &Inline::default(),
                            None,
                            base_size,
                            theme,
                            code_bg,
                            link_color,
                        );
                    }
                    append(
                        &mut block, &t, &inline, heading, base_size, theme, code_bg, link_color,
                    );
                }
            }
            Event::Code(t) => {
                if table.is_some() {
                    cell_text.push_str(&t);
                } else {
                    if let Some(prefix) = pending_item_prefix.take() {
                        append(
                            &mut block,
                            &prefix,
                            &Inline::default(),
                            None,
                            base_size,
                            theme,
                            code_bg,
                            link_color,
                        );
                    }
                    let mut st = Inline {
                        code: true,
                        ..Default::default()
                    };
                    st.bold = inline.bold;
                    append(
                        &mut block, &t, &st, heading, base_size, theme, code_bg, link_color,
                    );
                }
            }
            Event::SoftBreak => append(
                &mut block, " ", &inline, heading, base_size, theme, code_bg, link_color,
            ),
            Event::HardBreak => append(
                &mut block, "\n", &inline, heading, base_size, theme, code_bg, link_color,
            ),
            Event::Rule => {
                flush(ui, &mut block, quote_depth);
                let (r, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 8.0),
                    egui::Sense::hover(),
                );
                ui.painter().line_segment(
                    [
                        egui::Pos2::new(r.left(), r.center().y),
                        egui::Pos2::new(r.right(), r.center().y),
                    ],
                    Stroke::new(1.0, theme.border),
                );
            }
            Event::TaskListMarker(done) => {
                if let Some(prefix) = pending_item_prefix.take() {
                    append(
                        &mut block,
                        &prefix,
                        &Inline::default(),
                        None,
                        base_size,
                        theme,
                        code_bg,
                        link_color,
                    );
                }
                append(
                    &mut block,
                    if done { "☑ " } else { "☐ " },
                    &Inline::default(),
                    None,
                    base_size,
                    theme,
                    code_bg,
                    link_color,
                );
            }
            Event::Html(h) | Event::InlineHtml(h) => append(
                &mut block,
                &h,
                &Inline {
                    code: true,
                    ..Default::default()
                },
                None,
                base_size,
                theme,
                code_bg,
                link_color,
            ),
            _ => {}
        }
    }
    flush(ui, &mut block, quote_depth);
}

#[allow(clippy::too_many_arguments)]
fn append(
    block: &mut Block,
    text: &str,
    st: &Inline,
    heading: Option<HeadingLevel>,
    base: f32,
    theme: &UiTheme,
    code_bg: Color32,
    link_color: Color32,
) {
    let size = match heading {
        Some(HeadingLevel::H1) => base * 2.0,
        Some(HeadingLevel::H2) => base * 1.6,
        Some(HeadingLevel::H3) => base * 1.3,
        Some(HeadingLevel::H4) => base * 1.15,
        Some(_) => base * 1.05,
        None => base,
    };
    let font_id = if st.code {
        FontId::monospace(size * 0.95)
    } else {
        FontId::proportional(size)
    };
    let strong = st.bold || heading.is_some();
    let color = if st.link.is_some() {
        link_color
    } else if strong {
        if theme.dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        }
    } else {
        theme.text
    };
    let fmt = egui::text::TextFormat {
        font_id,
        color,
        italics: st.italic,
        underline: if st.link.is_some() {
            Stroke::new(1.0, link_color)
        } else {
            Stroke::NONE
        },
        strikethrough: if st.strike {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        background: if st.code {
            code_bg
        } else {
            Color32::TRANSPARENT
        },
        ..Default::default()
    };
    block.job.append(text, 0.0, fmt);
    block.has_text = true;
}
