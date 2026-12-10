//! Pure Elm/TEA interactive UI state machine.
//!
//! All state transitions happen without I/O so keyboard behavior can be
//! verified deterministically in unit tests.

use crate::config::SortKey;
use crate::sampler::ProcessInfo;

/// Normalized keyboard event consumed by `UiState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInput {
    /// Single printable character.
    Char(char),
    /// Tab key.
    Tab,
    /// Left arrow key.
    Left,
    /// Right arrow key.
    Right,
    /// Up arrow key.
    Up,
    /// Down arrow key.
    Down,
    /// PageUp key.
    PageUp,
    /// PageDown key.
    PageDown,
    /// Home key.
    Home,
    /// End key.
    End,
    /// Enter / Return key.
    Enter,
    /// Escape key.
    Esc,
    /// Backspace key.
    Backspace,
    /// Ctrl+C interrupt.
    CtrlC,
}

/// Pure interactive state matching Python `UI`.
#[derive(Debug, Clone, PartialEq)]
pub struct UiState {
    /// Active sort column.
    pub sort: SortKey,
    /// Reverse default sort direction when true.
    pub reverse: bool,
    /// Active case-insensitive process name filter.
    pub filter_text: String,
    /// True while typing into the `/` filter prompt.
    pub inputting: bool,
    /// Temporary buffer during filter editing.
    pub input_buf: String,
    /// Pause background sampling when true.
    pub paused: bool,
    /// Top visible row index in the process table.
    pub scroll: usize,
    /// Explicitly highlighted PID via Spacebar.
    pub selected_pid: Option<u32>,
    /// PID currently shown in the detail overlay.
    pub detail_pid: Option<u32>,
    /// True when the help overlay is visible.
    pub show_help: bool,
    /// True when the user requested exit.
    pub quit: bool,
    /// Enable color rendering when true.
    pub color: bool,
    /// Filtered and sorted PID list from the latest render pass.
    pub filtered_pids: Vec<u32>,
    /// Low percentage threshold for color ramp.
    pub th_lo: f64,
    /// High percentage threshold for color ramp.
    pub th_hi: f64,
}

impl UiState {
    /// Create a UI state from initial sort, color, and threshold settings.
    pub fn new(default_sort: SortKey, color: bool, th_lo: f64, th_hi: f64) -> Self {
        Self {
            sort: default_sort,
            reverse: false,
            filter_text: String::new(),
            inputting: false,
            input_buf: String::new(),
            paused: false,
            scroll: 0,
            selected_pid: None,
            detail_pid: None,
            show_help: false,
            quit: false,
            color,
            filtered_pids: Vec::new(),
            th_lo,
            th_hi,
        }
    }

    /// Process one normalized key event.
    pub fn handle_key(&mut self, key: KeyInput) {
        if self.inputting {
            self.handle_input(key);
            return;
        }
        if self.show_help {
            match key {
                KeyInput::Char('h' | '?') | KeyInput::Esc => self.show_help = false,
                KeyInput::Char('q') | KeyInput::CtrlC => self.quit = true,
                _ => {}
            }
            return;
        }
        if self.detail_pid.is_some() {
            match key {
                KeyInput::Esc | KeyInput::Enter | KeyInput::Char('h' | '?') => {
                    self.detail_pid = None;
                }
                KeyInput::Char('q') | KeyInput::CtrlC => self.quit = true,
                _ => {}
            }
            return;
        }

        match key {
            KeyInput::Char('q') | KeyInput::CtrlC => self.quit = true,
            KeyInput::Char(' ') => {
                if self.selected_pid.is_none() && !self.paused {
                    self.selected_pid = self.filtered_pids.first().copied();
                } else if self.selected_pid.is_some() {
                    self.selected_pid = None;
                }
            }
            KeyInput::Char('p') => self.paused = !self.paused,
            KeyInput::Tab | KeyInput::Right => {
                self.sort = self.sort.next();
                self.scroll = 0;
            }
            KeyInput::Left => {
                self.sort = self.sort.prev();
                self.scroll = 0;
            }
            KeyInput::Char('r') => self.reverse = !self.reverse,
            KeyInput::Char('/') => {
                self.inputting = true;
                self.input_buf = self.filter_text.clone();
            }
            KeyInput::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyInput::Down => self.scroll = self.scroll.saturating_add(1),
            KeyInput::PageUp | KeyInput::Home => self.scroll = 0,
            KeyInput::Char('c') => self.color = !self.color,
            KeyInput::Char('h' | '?') => self.show_help = true,
            KeyInput::Enter => {
                if let Some(target) = self
                    .selected_pid
                    .or_else(|| self.filtered_pids.first().copied())
                {
                    self.detail_pid = Some(target);
                }
            }
            KeyInput::PageDown
            | KeyInput::End
            | KeyInput::Esc
            | KeyInput::Backspace
            | KeyInput::Char(_) => {}
        }
    }

    fn handle_input(&mut self, key: KeyInput) {
        match key {
            KeyInput::Enter => {
                self.filter_text = self.input_buf.trim().to_string();
                self.inputting = false;
                self.scroll = 0;
            }
            KeyInput::Esc => self.inputting = false,
            KeyInput::Backspace => {
                self.input_buf.pop();
            }
            KeyInput::Char(c) if !c.is_control() => self.input_buf.push(c),
            _ => {}
        }
    }
}

/// Filter and sort process rows according to `ui` settings.
pub fn sort_and_filter(infos: &[ProcessInfo], ui: &UiState) -> Vec<ProcessInfo> {
    let needle = ui.filter_text.to_ascii_lowercase();
    let mut out: Vec<ProcessInfo> = if needle.is_empty() {
        infos.to_vec()
    } else {
        infos
            .iter()
            .filter(|i| i.name.to_ascii_lowercase().contains(&needle))
            .cloned()
            .collect()
    };

    match ui.sort {
        SortKey::Cpu => out.sort_by(|a, b| {
            let ord = b.cpu.total_cmp(&a.cpu);
            if ui.reverse {
                ord.reverse()
            } else {
                ord
            }
        }),
        SortKey::Mem => out.sort_by(|a, b| {
            let ord = b.mem.total_cmp(&a.mem);
            if ui.reverse {
                ord.reverse()
            } else {
                ord
            }
        }),
        SortKey::Pid => out.sort_by(|a, b| {
            let ord = a.pid.cmp(&b.pid);
            if ui.reverse {
                ord.reverse()
            } else {
                ord
            }
        }),
        SortKey::Name => out.sort_by(|a, b| {
            let ord = a
                .name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase());
            if ui.reverse {
                ord.reverse()
            } else {
                ord
            }
        }),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_procs() -> Vec<ProcessInfo> {
        vec![
            ProcessInfo {
                pid: 300,
                name: "Zebra".to_string(),
                cpu: 10.0,
                mem: 5.0,
            },
            ProcessInfo {
                pid: 100,
                name: "alpha".to_string(),
                cpu: 45.0,
                mem: 12.0,
            },
            ProcessInfo {
                pid: 200,
                name: "Beta".to_string(),
                cpu: 20.0,
                mem: 30.0,
            },
        ]
    }

    #[test]
    fn sort_and_filter_matches_python_semantics() {
        let procs = sample_procs();
        let mut ui = UiState::new(SortKey::Cpu, true, 50.0, 80.0);

        let by_cpu: Vec<u32> = sort_and_filter(&procs, &ui).iter().map(|p| p.pid).collect();
        assert_eq!(by_cpu, vec![100, 200, 300]);

        ui.reverse = true;
        let by_cpu_rev: Vec<u32> = sort_and_filter(&procs, &ui).iter().map(|p| p.pid).collect();
        assert_eq!(by_cpu_rev, vec![300, 200, 100]);

        ui.reverse = false;
        ui.sort = SortKey::Mem;
        let by_mem: Vec<u32> = sort_and_filter(&procs, &ui).iter().map(|p| p.pid).collect();
        assert_eq!(by_mem, vec![200, 100, 300]);

        ui.sort = SortKey::Pid;
        let by_pid: Vec<u32> = sort_and_filter(&procs, &ui).iter().map(|p| p.pid).collect();
        assert_eq!(by_pid, vec![100, 200, 300]);

        ui.sort = SortKey::Name;
        let by_name: Vec<u32> = sort_and_filter(&procs, &ui).iter().map(|p| p.pid).collect();
        assert_eq!(by_name, vec![100, 200, 300]);

        ui.filter_text = "ET".to_string();
        let filtered: Vec<u32> = sort_and_filter(&procs, &ui).iter().map(|p| p.pid).collect();
        assert_eq!(filtered, vec![200]);
    }

    #[test]
    fn key_handling_respects_overlay_precedence() {
        let mut ui = UiState::new(SortKey::Cpu, true, 50.0, 80.0);
        ui.filtered_pids = vec![10, 20, 30];

        // Enter filter mode and type
        ui.handle_key(KeyInput::Char('/'));
        assert!(ui.inputting);
        ui.handle_key(KeyInput::Char('p')); // must not toggle pause while inputting
        assert!(!ui.paused);
        ui.handle_key(KeyInput::Char('y'));
        ui.handle_key(KeyInput::Char(' '));
        ui.handle_key(KeyInput::Backspace);
        ui.handle_key(KeyInput::Char('t'));
        ui.handle_key(KeyInput::Enter);
        assert!(!ui.inputting);
        assert_eq!(ui.filter_text, "pyt");

        // Escape cancels without changing filter_text
        ui.handle_key(KeyInput::Char('/'));
        ui.handle_key(KeyInput::Char('x'));
        ui.handle_key(KeyInput::Esc);
        assert!(!ui.inputting);
        assert_eq!(ui.filter_text, "pyt");

        // Help overlay blocks table actions
        ui.handle_key(KeyInput::Char('?'));
        assert!(ui.show_help);
        ui.handle_key(KeyInput::Char('r'));
        assert!(!ui.reverse);
        ui.handle_key(KeyInput::Esc);
        assert!(!ui.show_help);

        // Space selection and Enter detail overlay
        ui.handle_key(KeyInput::Char(' '));
        assert_eq!(ui.selected_pid, Some(10));
        ui.handle_key(KeyInput::Enter);
        assert_eq!(ui.detail_pid, Some(10));
        ui.handle_key(KeyInput::Enter);
        assert_eq!(ui.detail_pid, None);

        // Quit key
        ui.handle_key(KeyInput::Char('q'));
        assert!(ui.quit);
    }

    #[test]
    fn sort_scroll_and_color_keys_update_state() {
        let mut ui = UiState::new(SortKey::Cpu, true, 50.0, 80.0);
        ui.handle_key(KeyInput::Down);
        ui.handle_key(KeyInput::Down);
        assert_eq!(ui.scroll, 2);
        ui.handle_key(KeyInput::Up);
        assert_eq!(ui.scroll, 1);
        ui.handle_key(KeyInput::Tab);
        assert_eq!(ui.sort, SortKey::Mem);
        assert_eq!(ui.scroll, 0);
        ui.handle_key(KeyInput::Left);
        assert_eq!(ui.sort, SortKey::Cpu);
        ui.handle_key(KeyInput::Char('c'));
        assert!(!ui.color);
        ui.handle_key(KeyInput::Char('p'));
        assert!(ui.paused);
    }
}
