//! Pure layout computation and hit-testing for the interactive dashboard.
//!
//! The renderer and the mouse handler both use the exact same [`Layout`], so
//! a click on a rendered row maps to the same item that was drawn there.

use super::app::App;
use super::model::{ListLine, Rect, Screen, Viewport};
use super::text::{BANNER_PILL_WIDTH, BANNER_WORDMARK_WIDTH};

pub const MIN_WIDTH: u16 = 40;
pub const MIN_HEIGHT: u16 = 15;
pub const BACK_CHIP: &str = "[← Back]";
pub const BACK_CHIP_WIDTH: u16 = 8;
/// Menu items: Status, Start Core, Stop Core, Jobs, Tools, Channels,
/// Profile, Version, Help, Quit.
pub const MENU_ITEM_COUNT: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerKind {
    Full,
    Pill,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Divider {
    Vertical { x: u16, y: u16, height: u16 },
    Horizontal { x: u16, y: u16, width: u16 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobsLayout {
    pub list_area: Rect,
    pub detail_area: Rect,
    pub list_inner_width: u16,
    pub detail_inner_width: u16,
    pub list_total_lines: usize,
    pub list_start: usize,
    pub list_visible_rows: usize,
    pub visible_lines: Vec<(ListLine, Rect)>,
    pub divider: Divider,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub viewport: Viewport,
    pub too_small: bool,
    pub banner: Option<BannerKind>,
    pub menu_heading: Option<Rect>,
    pub menu_items: Vec<(usize, Rect)>,
    pub back: Option<Rect>,
    pub profile_field: Option<Rect>,
    pub message_row: Option<Rect>,
    pub hints_row: Option<Rect>,
    pub content: Option<Rect>,
    pub jobs: Option<JobsLayout>,
}

impl Layout {
    fn empty(viewport: Viewport) -> Self {
        Self {
            viewport,
            too_small: false,
            banner: None,
            menu_heading: None,
            menu_items: Vec::new(),
            back: None,
            profile_field: None,
            message_row: None,
            hints_row: None,
            content: None,
            jobs: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    None,
    Back,
    ProfileField,
    MenuItem(usize),
    JobRow(usize),
    JobsList,
    JobsDetail,
    Content,
}

pub fn layout(app: &App) -> Layout {
    let viewport = app.viewport;
    let mut result = Layout::empty(viewport);
    if viewport.width < MIN_WIDTH || viewport.height < MIN_HEIGHT {
        result.too_small = true;
        return result;
    }
    let width = viewport.width;
    let height = viewport.height;
    let has_message = app.message.is_some();
    let hints_y = height - 1;
    let profile_y = height - 2;
    let bottom_start = if has_message { height - 3 } else { profile_y };
    result.hints_row = Some(Rect::row(0, hints_y, width));
    result.profile_field = Some(Rect::row(0, profile_y, width));
    if has_message {
        result.message_row = Some(Rect::row(0, height - 3, width));
    }

    match app.screen {
        Screen::Menu => {
            let available = bottom_start;
            let full_banner =
                width >= BANNER_WORDMARK_WIDTH as u16 && available >= 8 + MENU_ITEM_COUNT as u16;
            let pill_banner = !full_banner
                && width >= BANNER_PILL_WIDTH as u16
                && available >= 4 + MENU_ITEM_COUNT as u16;
            let mut y = 0u16;
            if full_banner {
                result.banner = Some(BannerKind::Full);
                y = 8;
                if available >= 10 + MENU_ITEM_COUNT as u16 {
                    result.menu_heading = Some(Rect::row(0, y, width));
                    y += 2;
                }
            } else if pill_banner {
                result.banner = Some(BannerKind::Pill);
                y = 4;
                if available >= 6 + MENU_ITEM_COUNT as u16 {
                    result.menu_heading = Some(Rect::row(0, y, width));
                    y += 2;
                }
            } else if available >= 2 + MENU_ITEM_COUNT as u16 {
                result.menu_heading = Some(Rect::row(0, 0, width));
                y = 2;
            }
            for index in 0..MENU_ITEM_COUNT {
                let row = y + index as u16;
                if row >= available {
                    break;
                }
                result.menu_items.push((index, Rect::row(0, row, width)));
            }
        }
        Screen::Status
        | Screen::Version
        | Screen::Help
        | Screen::Jobs
        | Screen::Tools
        | Screen::Channels
        | Screen::Profile => {
            result.back = Some(Rect::row(0, 0, BACK_CHIP_WIDTH));
            let content_y = 2u16;
            let content = Rect {
                x: 0,
                y: content_y,
                width,
                height: bottom_start.saturating_sub(content_y),
            };
            result.content = Some(content);
            if app.screen == Screen::Jobs {
                result.jobs = Some(jobs_layout(app, content));
            }
        }
    }
    result
}

fn jobs_layout(app: &App, content: Rect) -> JobsLayout {
    let width = content.width;
    let two_column = width >= 96 && content.height >= 12;
    let (list_area, detail_area, divider) = if two_column {
        let list_width = ((width as u32 * 45 / 100) as u16)
            .clamp(36, 64)
            .min(width.saturating_sub(34));
        let divider_x = list_width + 1;
        let detail_x = list_width + 3;
        (
            Rect {
                x: 0,
                y: content.y,
                width: list_width,
                height: content.height,
            },
            Rect {
                x: detail_x,
                y: content.y,
                width: width.saturating_sub(detail_x),
                height: content.height,
            },
            Divider::Vertical {
                x: divider_x,
                y: content.y,
                height: content.height,
            },
        )
    } else {
        let list_height = ((content.height as u32 * 2 / 5) as u16)
            .clamp(4, 10)
            .min(content.height.saturating_sub(4));
        let divider_y = content.y + list_height;
        let detail_y = divider_y + 1;
        (
            Rect {
                x: 0,
                y: content.y,
                width,
                height: list_height,
            },
            Rect {
                x: 0,
                y: detail_y,
                width,
                height: content.y + content.height - detail_y,
            },
            Divider::Horizontal {
                x: 0,
                y: divider_y,
                width,
            },
        )
    };
    let lines = app.jobs.list_lines();
    let total = lines.len();
    let visible_rows = list_area.height as usize;
    let max_scroll = total.saturating_sub(visible_rows);
    let start = app.jobs.list_scroll.min(max_scroll);
    let visible_lines = lines
        .into_iter()
        .skip(start)
        .take(visible_rows)
        .enumerate()
        .map(|(offset, line)| {
            (
                line,
                Rect::row(list_area.x, list_area.y + offset as u16, list_area.width),
            )
        })
        .collect();
    JobsLayout {
        list_area,
        detail_area,
        list_inner_width: list_area.width.saturating_sub(2).max(1),
        detail_inner_width: detail_area.width.saturating_sub(4).max(1),
        list_total_lines: total,
        list_start: start,
        list_visible_rows: visible_rows,
        visible_lines,
        divider,
    }
}

pub fn hit_test(app: &App, column: u16, row: u16) -> Target {
    if app.editor.is_some() {
        return Target::None;
    }
    let screen = layout(app);
    if screen.too_small {
        return Target::None;
    }
    if let Some(back) = screen.back {
        if back.contains(column, row) {
            return Target::Back;
        }
    }
    if let Some(profile) = screen.profile_field {
        if profile.contains(column, row) {
            return Target::ProfileField;
        }
    }
    match app.screen {
        Screen::Menu => {
            for (index, rect) in &screen.menu_items {
                if rect.contains(column, row) {
                    return Target::MenuItem(*index);
                }
            }
            Target::None
        }
        Screen::Jobs => {
            if let Some(jobs) = &screen.jobs {
                if jobs.detail_area.contains(column, row) {
                    return Target::JobsDetail;
                }
                for (line, rect) in &jobs.visible_lines {
                    if let ListLine::Job(index) = line {
                        if rect.contains(column, row) {
                            return Target::JobRow(*index);
                        }
                    }
                }
                if jobs.list_area.contains(column, row) {
                    return Target::JobsList;
                }
            }
            Target::None
        }
        Screen::Status
        | Screen::Version
        | Screen::Help
        | Screen::Tools
        | Screen::Channels
        | Screen::Profile => {
            if let Some(content) = screen.content {
                if content.contains(column, row) {
                    return Target::Content;
                }
            }
            Target::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::model::{JobList, JobSummary};
    use std::path::PathBuf;

    fn app_at(width: u16, height: u16) -> App {
        App::new(
            Some(PathBuf::from("/synthetic/comgu5")),
            Viewport { width, height },
            0,
        )
    }

    fn summary(id: &str) -> JobSummary {
        JobSummary {
            id: id.to_owned(),
            kind: "exec".to_owned(),
            state: "running".to_owned(),
            preview: "echo hello".to_owned(),
        }
    }

    #[test]
    fn menu_layout_has_full_banner_and_all_items_at_80x24() {
        let app = app_at(80, 24);
        let l = layout(&app);
        assert!(!l.too_small);
        assert_eq!(l.banner, Some(BannerKind::Full));
        assert_eq!(l.menu_items.len(), MENU_ITEM_COUNT);
        assert_eq!(l.menu_heading, Some(Rect::row(0, 8, 80)));
        for (index, (item, rect)) in l.menu_items.iter().enumerate() {
            assert_eq!(*item, index);
            assert_eq!(rect.x, 0);
            assert_eq!(rect.width, 80);
            assert_eq!(rect.height, 1);
        }
        assert_eq!(hit_test(&app, 10, l.menu_items[0].1.y), Target::MenuItem(0));
        assert_eq!(
            hit_test(&app, 79, l.menu_items[MENU_ITEM_COUNT - 1].1.y),
            Target::MenuItem(MENU_ITEM_COUNT - 1)
        );
        assert!(l.menu_items[MENU_ITEM_COUNT - 1].1.y < 22);
        assert_eq!(hit_test(&app, 5, 23), Target::None);
        assert_eq!(hit_test(&app, 5, 22), Target::ProfileField);
        assert_eq!(l.profile_field, Some(Rect::row(0, 22, 80)));
        assert_eq!(l.hints_row, Some(Rect::row(0, 23, 80)));
        assert_eq!(l.back, None);
    }

    #[test]
    fn compact_menu_drops_to_pill_and_then_plain_items_when_short() {
        let pill = layout(&app_at(60, 17));
        assert_eq!(pill.banner, Some(BannerKind::Pill));
        assert_eq!(pill.menu_items.len(), MENU_ITEM_COUNT);
        assert!(pill.menu_items[MENU_ITEM_COUNT - 1].1.y < 15);

        let plain = layout(&app_at(60, 15));
        assert_eq!(plain.banner, None);
        assert_eq!(plain.menu_heading, Some(Rect::row(0, 0, 60)));
        assert_eq!(plain.menu_items.len(), MENU_ITEM_COUNT);
        assert!(plain.menu_items[MENU_ITEM_COUNT - 1].1.y < 13);

        let mut app = app_at(80, 24);
        app.message = Some(crate::tui::model::Message {
            kind: crate::tui::model::MessageKind::Info,
            text: "message".to_owned(),
        });
        let tight = layout(&app);
        assert!(!tight.too_small);
        assert_eq!(tight.banner, Some(BannerKind::Full));
        assert_eq!(tight.menu_items.len(), MENU_ITEM_COUNT);
        assert!(tight.menu_items[MENU_ITEM_COUNT - 1].1.y < 21);
        assert_eq!(tight.message_row, Some(Rect::row(0, 21, 80)));

        let mut app = app_at(60, 15);
        app.message = Some(crate::tui::model::Message {
            kind: crate::tui::model::MessageKind::Info,
            text: "message".to_owned(),
        });
        let edge = layout(&app);
        assert!(!edge.too_small);
        assert_eq!(edge.banner, None);
        assert_eq!(edge.menu_items.len(), MENU_ITEM_COUNT);
        assert!(edge.menu_items[MENU_ITEM_COUNT - 1].1.y < 12);
        assert_eq!(edge.message_row, Some(Rect::row(0, 12, 60)));

        let tiny = layout(&app_at(39, 15));
        assert!(tiny.too_small);
        assert_eq!(hit_test(&app_at(39, 15), 0, 0), Target::None);
        assert!(layout(&app_at(80, 14)).too_small);
    }

    #[test]
    fn view_screens_have_clickable_back_chip_and_content_area() {
        let mut app = app_at(80, 24);
        app.open_help();
        let l = layout(&app);
        assert_eq!(l.back, Some(Rect::row(0, 0, 8)));
        assert_eq!(
            l.content,
            Some(Rect {
                x: 0,
                y: 2,
                width: 80,
                height: 20
            })
        );
        assert_eq!(hit_test(&app, 0, 0), Target::Back);
        assert_eq!(hit_test(&app, 7, 0), Target::Back);
        assert_eq!(hit_test(&app, 8, 0), Target::None);
        assert_eq!(hit_test(&app, 40, 10), Target::Content);
        assert_eq!(hit_test(&app, 40, 22), Target::ProfileField);
    }

    #[test]
    fn jobs_layout_stacks_at_80_columns_and_hit_tests_rows_and_panes() {
        let mut app = app_at(80, 24);
        let jobs = JobList {
            running: vec![summary("job-2")],
            history: vec![summary("job-1"), summary("job-0")],
            truncated: false,
        };
        let _ = app.on_jobs_list_result(Ok(jobs), 10);
        app.open_jobs();
        let l = layout(&app);
        let jl = l.jobs.as_ref().unwrap();
        assert!(matches!(jl.divider, Divider::Horizontal { .. }));
        assert_eq!(
            jl.list_area,
            Rect {
                x: 0,
                y: 2,
                width: 80,
                height: 8
            }
        );
        assert_eq!(
            jl.detail_area,
            Rect {
                x: 0,
                y: 11,
                width: 80,
                height: 11
            }
        );
        assert_eq!(jl.list_total_lines, 5);
        assert_eq!(jl.list_visible_rows, 8);
        assert_eq!(jl.visible_lines.len(), 5);
        // Line 0 is the Running section header, lines 1.. are jobs.
        assert_eq!(
            jl.visible_lines[0].0,
            ListLine::Section {
                title: "Running",
                count: 1
            }
        );
        assert_eq!(jl.visible_lines[1].0, ListLine::Job(0));
        assert_eq!(jl.visible_lines[1].1, Rect::row(0, 3, 80));
        assert_eq!(hit_test(&app, 10, 2), Target::JobsList);
        assert_eq!(hit_test(&app, 10, 3), Target::JobRow(0));
        assert_eq!(hit_test(&app, 10, 4), Target::JobsList);
        assert_eq!(hit_test(&app, 10, 11), Target::JobsDetail);
        assert_eq!(hit_test(&app, 10, 21), Target::JobsDetail);
    }

    #[test]
    fn jobs_layout_uses_two_columns_on_wide_terminals() {
        let mut app = app_at(120, 30);
        let _ = app.on_jobs_list_result(
            Ok(JobList {
                running: vec![summary("job-2")],
                history: vec![summary("job-1")],
                truncated: false,
            }),
            10,
        );
        app.open_jobs();
        let l = layout(&app);
        let jl = l.jobs.as_ref().unwrap();
        assert!(matches!(jl.divider, Divider::Vertical { .. }));
        assert_eq!(jl.list_area.width, 54);
        assert_eq!(
            jl.divider,
            Divider::Vertical {
                x: 55,
                y: 2,
                height: 26
            }
        );
        assert_eq!(jl.detail_area.x, 57);
        assert_eq!(jl.detail_area.width, 63);
        assert!(jl.list_inner_width >= 50);
        assert!(jl.detail_inner_width >= 50);
        assert_eq!(hit_test(&app, 10, 3), Target::JobRow(0));
        assert_eq!(hit_test(&app, 56, 3), Target::None);
        assert_eq!(hit_test(&app, 60, 3), Target::JobsDetail);
    }

    #[test]
    fn jobs_layout_scrolls_the_visible_window_and_clamps_offsets() {
        let mut app = app_at(80, 24);
        let history: Vec<JobSummary> = (0..20).map(|i| summary(&format!("job-{i}"))).collect();
        let _ = app.on_jobs_list_result(
            Ok(JobList {
                running: Vec::new(),
                history: history.clone(),
                truncated: false,
            }),
            10,
        );
        app.open_jobs();
        // 1 section header + 20 jobs = 21 lines, 8 visible rows -> max scroll 13.
        app.jobs.list_scroll = 100;
        let l = layout(&app);
        let jl = l.jobs.as_ref().unwrap();
        assert_eq!(jl.list_total_lines, 21);
        assert_eq!(jl.list_start, 13);
        assert_eq!(jl.visible_lines.len(), 8);
        assert_eq!(jl.visible_lines[0].0, ListLine::Job(12));
        assert_eq!(hit_test(&app, 0, 2), Target::JobRow(12));
        assert_eq!(hit_test(&app, 0, 9), Target::JobRow(19));
    }
}
