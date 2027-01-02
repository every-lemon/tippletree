use std::collections::HashMap;
use std::io::{self, stdout, IsTerminal, Write};
use std::time::{Duration, Instant};

use crate::backend::TermBackend;
use crate::core::{CoreCommand, CoreRuntime};
use crate::mock::MockFeed;
use crate::prefs::{load_prefs, save_prefs, TuiPrefs};
use crate::state::{
    AppEvent, Effect, Event, JobOutput, JobView, MapFileView, MapView, SideTab, TuiState,
};
use crate::terminal::TerminalGuard;
use crate::ui;
use crossterm::event::{self as ct_event, Event as CtEvent, KeyEventKind};

pub enum Backend {
    Core(CoreRuntime),
    Mock(MockFeed),
}

impl Backend {
    pub fn launch() -> Self {
        match tipple_config::load() {
            Ok(config) => match CoreRuntime::start(config) {
                Ok(runtime) => Backend::Core(runtime),
                Err(_) => Backend::Mock(MockFeed::new()),
            },
            Err(_) => Backend::Mock(MockFeed::new()),
        }
    }

    pub fn is_core(&self) -> bool {
        matches!(self, Backend::Core(_))
    }

    pub fn reload_config(&mut self, config: &tipple_config::Config) {
        if let Backend::Core(runtime) = self {
            runtime.send(CoreCommand::ReloadConfig(config.clone()));
        }
    }

    pub fn dispatch(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match self {
                Backend::Mock(feed) => feed.on_effect(&effect),
                Backend::Core(runtime) => {
                    let command = match effect {
                        Effect::Quit => CoreCommand::Quit,
                        Effect::Submit(text) => CoreCommand::Submit(text),
                        Effect::SubmitTemplate(input) => CoreCommand::SubmitTemplate(input),
                        Effect::Interrupt => CoreCommand::Cancel,
                        Effect::Approve {
                            request_id,
                            decision,
                        } => CoreCommand::Approve {
                            request_id,
                            decision,
                        },
                        Effect::ResolveReview {
                            request_id,
                            response,
                        } => CoreCommand::ResolveReview {
                            request_id,
                            response,
                        },
                        Effect::ResolveSecondOpinion {
                            request_id,
                            override_reason,
                        } => CoreCommand::ResolveSecondOpinion {
                            request_id,
                            override_reason,
                        },
                        Effect::RenameSession { id, title } => {
                            CoreCommand::RenameSession { id, title }
                        }
                        Effect::SetSessionPinned { id, pinned } => {
                            CoreCommand::SetSessionPinned { id, pinned }
                        }
                        Effect::SetSessionTags { id, tags } => {
                            CoreCommand::SetSessionTags { id, tags }
                        }
                        Effect::SetSessionFolder { id, folder } => {
                            CoreCommand::SetSessionFolder { id, folder }
                        }
                        Effect::AddBookmark {
                            message_index,
                            label,
                        } => CoreCommand::AddBookmark {
                            message_index,
                            label,
                        },
                        Effect::RemoveBookmark { message_index } => {
                            CoreCommand::RemoveBookmark { message_index }
                        }
                        Effect::SetAgent(name) => CoreCommand::SetAgent(name),
                        Effect::Compact => CoreCommand::Compact,
                        Effect::CompactPreview => CoreCommand::CompactPreview,
                        Effect::CompactWithSummary(summary) => {
                            CoreCommand::CompactWithSummary(summary)
                        }
                        Effect::RefreshWorkspace => CoreCommand::RefreshWorkspace,
                        Effect::GitCommand(command) => CoreCommand::GitCommand(command),
                        Effect::GitWorkflowCommand(command) => {
                            CoreCommand::GitWorkflowCommand(command)
                        }
                        Effect::UndoLast => CoreCommand::UndoLast,
                        Effect::ListCheckpoints => CoreCommand::ListCheckpoints,
                        Effect::RevertToCheckpoint(id) => CoreCommand::RevertToCheckpoint(id),
                        Effect::Rewind {
                            keep_user_messages,
                            revert_checkpoint,
                        } => CoreCommand::Rewind {
                            keep_user_messages,
                            revert_checkpoint,
                        },
                        Effect::RunSkill(name) => CoreCommand::RunSkill(name),
                        Effect::SearchSessions(query) => CoreCommand::SearchSessions(query),
                        Effect::ExportSession(id) => CoreCommand::ExportSession(id),
                        Effect::ImportSession(path) => CoreCommand::ImportSession(path),
                        Effect::SwitchModel { provider, model } => {
                            CoreCommand::SwitchModel { provider, model }
                        }
                        Effect::NewSession => CoreCommand::NewSession,
                        Effect::ForkSession(label) => CoreCommand::ForkSession(label),
                        Effect::ForkSessionAt {
                            user_messages,
                            from_user,
                            label,
                        } => CoreCommand::ForkSessionAt {
                            user_messages,
                            from_user,
                            label,
                        },
                        Effect::ResumeSession(id) => CoreCommand::ResumeSession(id),
                        Effect::ResumeSessionAt { id, message_index } => {
                            CoreCommand::ResumeSessionAt { id, message_index }
                        }
                        Effect::CreatePr { title } => CoreCommand::CreatePr { title },
                        Effect::ReviewPr { number, apply } => {
                            CoreCommand::ReviewPr { number, apply }
                        }
                        Effect::WatchCi { number, once, fix } => {
                            CoreCommand::WatchCi { number, once, fix }
                        }
                        Effect::IssueCommand(raw) => CoreCommand::IssueCommand(raw),
                        Effect::CommitCommand(raw) => CoreCommand::CommitCommand(raw),
                        Effect::AuditCommand(raw) => CoreCommand::AuditCommand(raw),
                        Effect::RefreshSessions => CoreCommand::RefreshSessions,
                        Effect::DeleteSession(id) => CoreCommand::DeleteSession(id),
                        Effect::SaveProvider {
                            provider,
                            api_key,
                            model,
                        } => CoreCommand::SaveProvider {
                            provider,
                            api_key,
                            model,
                        },
                        Effect::SaveTheme { theme } => CoreCommand::SaveTheme { theme },
                        Effect::SaveChannel { channel } => CoreCommand::SaveChannel { channel },
                        Effect::RefreshUsage => continue,
                        Effect::RefreshJobs => continue,
                        Effect::RefreshMap => continue,
                        Effect::ChangeWorkspace(path) => {
                            let _ = crate::workspaces::remember(&path);
                            CoreCommand::ChangeWorkspace(path)
                        }
                        Effect::RefreshPermissions => CoreCommand::RefreshPermissions,
                        Effect::TogglePermission(entry) => CoreCommand::TogglePermission(entry),
                        Effect::RemoveSessionGrant(entry) => CoreCommand::RemoveSessionGrant(entry),
                        Effect::OpenFile { .. } => continue,
                    };
                    runtime.send(command);
                }
            }
        }
    }

    pub fn drain(&mut self, state: &mut TuiState) -> bool {
        let mut drained = false;
        if let Backend::Core(runtime) = self {
            while let Some(event) = runtime.try_recv() {
                state.apply(Event::App(event));
                drained = true;
            }
        }
        drained
    }

    pub fn drain_events(&mut self) -> Vec<AppEvent> {
        let mut events = Vec::new();
        if let Backend::Core(runtime) = self {
            while let Some(event) = runtime.try_recv() {
                events.push(event);
            }
        }
        events
    }

    pub fn tick(&mut self, state: &mut TuiState, dt: u64) {
        if let Backend::Mock(feed) = self {
            state.apply(Event::Tick(dt));
            for event in feed.tick(dt) {
                state.apply(Event::App(event));
            }
        } else {
            state.apply(Event::Tick(dt));
        }
    }

    pub fn shutdown(&mut self) {
        if let Backend::Core(runtime) = self {
            runtime.shutdown();
        }
    }
}

pub struct Session {
    pub state: TuiState,
    pub feed: MockFeed,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            state: TuiState::new(),
            feed: MockFeed::new(),
        }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Tick(dt) => {
                self.state.apply(Event::Tick(dt));
                for app_event in self.feed.tick(dt) {
                    self.state.apply(Event::App(app_event));
                }
            }
            other => {
                let effects = self.state.apply(other);
                for effect in &effects {
                    self.feed.on_effect(effect);
                }
            }
        }
    }
}

pub fn refresh_usage(state: &mut TuiState) {
    if let Ok(view) = crate::usage::load_default(crate::usage::DEFAULT_DAYS) {
        state.apply(Event::App(AppEvent::UsageLedger(view)));
    }
}

pub fn refresh_jobs(state: &mut TuiState) {
    let registry = tipple_jobs::JobRegistry::from_env();
    let records = registry.list().unwrap_or_default();
    let now = tipple_jobs::now_ms();
    let jobs = records
        .iter()
        .map(|record| {
            let status = match record.status {
                tipple_jobs::JobStatus::Exited => match record.exit_code {
                    Some(code) => format!("exited({code})"),
                    None => "exited".to_string(),
                },
                other => other.label().to_string(),
            };
            JobView {
                id: record.id.clone(),
                command: record.command.clone(),
                status,
                pid: record.pid,
                elapsed_ms: record.elapsed_ms(now),
                running: record.status.is_running(),
            }
        })
        .collect();
    let output = records.first().map(|record| {
        let raw = registry.tail(&record.id, 16 * 1024).unwrap_or_default();
        let lines: Vec<String> = raw
            .lines()
            .rev()
            .take(12)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(str::to_string)
            .collect();
        JobOutput {
            id: record.id.clone(),
            lines,
        }
    });
    state.apply(Event::App(AppEvent::JobsUpdated { jobs, output }));
}

pub fn refresh_map(state: &mut TuiState) {
    let cwd = if state.cwd.trim().is_empty() {
        std::env::current_dir().unwrap_or_default()
    } else {
        std::path::PathBuf::from(&state.cwd)
    };
    let repo_map = tipple_tools::build_repo_map(&cwd);
    let files = repo_map
        .files
        .iter()
        .map(|file| MapFileView {
            path: file.path.clone(),
            language: file.language.clone(),
            rank_micros: (file.rank * 1_000_000.0).round() as u64,
            symbols: file
                .symbols
                .iter()
                .take(24)
                .map(|symbol| format!("{} {}:{}", symbol.kind, symbol.name, symbol.line))
                .collect(),
            deps: file.deps.clone(),
            dependents: file.dependents.len(),
        })
        .collect();
    state.apply(Event::App(AppEvent::MapUpdated(MapView {
        files,
        total_files: repo_map.files.len(),
        total_symbols: repo_map.total_symbols(),
        edges: repo_map.edges,
    })));
}

pub fn sync_backends(state: &TuiState, backends: &mut HashMap<u64, Backend>) {
    let ids: Vec<u64> = state.session_tabs.iter().map(|tab| tab.id).collect();
    let stale: Vec<u64> = backends
        .keys()
        .filter(|id| !ids.contains(id))
        .cloned()
        .collect();
    for id in stale {
        if let Some(mut backend) = backends.remove(&id) {
            backend.shutdown();
        }
    }
    for id in ids {
        backends.entry(id).or_insert_with(Backend::launch);
    }
}

pub fn drive(
    state: &mut TuiState,
    backends: &mut HashMap<u64, Backend>,
    event: Event,
) -> Vec<Effect> {
    let mut effects = state.apply(event);
    state.refresh_file_links();
    let returned = effects.clone();
    let refresh = effects.contains(&Effect::RefreshUsage);
    let refresh_jobs_now = effects.contains(&Effect::RefreshJobs);
    let refresh_map_now = effects.contains(&Effect::RefreshMap);
    effects.retain(|effect| {
        *effect != Effect::RefreshUsage
            && *effect != Effect::RefreshJobs
            && *effect != Effect::RefreshMap
    });
    let active_id = state.active_tab_id();
    if let Some(backend) = backends.get_mut(&active_id) {
        backend.dispatch(effects);
    }
    sync_backends(state, backends);
    let active_id = state.active_tab_id();
    let drained = if let Some(backend) = backends.get_mut(&active_id) {
        backend.drain(state)
    } else {
        false
    };
    if refresh || (drained && state.tab == SideTab::Usage && state.sidebar_open) {
        refresh_usage(state);
    }
    if refresh_jobs_now || (drained && state.tab == SideTab::Jobs && state.sidebar_open) {
        refresh_jobs(state);
    }
    if refresh_map_now {
        refresh_map(state);
    }
    returned
}

fn drain_background_tabs(state: &mut TuiState, backends: &mut HashMap<u64, Backend>) {
    let active_id = state.active_tab_id();
    for (tab_id, backend) in backends.iter_mut() {
        if *tab_id == active_id {
            continue;
        }
        for event in backend.drain_events() {
            state.apply_tab_event(*tab_id, event);
        }
    }
}

pub fn osc_title_sequence(title: &str) -> String {
    let clean: String = title.chars().filter(|ch| !ch.is_control()).collect();
    format!("\x1b]2;{clean}\x07")
}

pub fn osc_notify_sequence(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|ch| {
            if ch == ';' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect();
    format!("\x1b]777;notify;Tipple;{clean}\x07")
}

pub fn run_notify_command(command: &str, text: &str) {
    let command = command.trim().to_string();
    if command.is_empty() {
        return;
    }
    let text = text.to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(command)
            .env("TIPPLETREE_NOTIFY_TITLE", "Tipple")
            .env("TIPPLETREE_NOTIFY_BODY", text)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

pub fn osc52_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64_encode(text.as_bytes()))
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn initial_theme() -> Option<String> {
    for key in ["TIPPLE_TREE_THEME", "TIPPLETREE_THEME"] {
        if let Ok(value) = std::env::var(key) {
            let name = value.trim().to_ascii_lowercase();
            if crate::theme::theme_names().contains(&name.as_str()) {
                return Some(name);
            }
        }
    }
    if let Ok(config) = tipple_config::load() {
        let name = config.general.theme.trim().to_ascii_lowercase();
        if crate::theme::theme_names().contains(&name.as_str()) {
            return Some(name);
        }
    }
    None
}

pub fn run() -> io::Result<()> {
    let mut guard = TerminalGuard::enter()?;
    let mut terminal = TermBackend::new()?;
    let result = event_loop(&mut terminal, &mut guard);
    guard.restore();
    result
}

fn handle_open_effects(
    effects: &[Effect],
    state: &mut TuiState,
    terminal: &mut TermBackend,
    guard: &mut TerminalGuard,
) -> io::Result<()> {
    for effect in effects {
        let Effect::OpenFile { path, line } = effect else {
            continue;
        };
        let config = tipple_config::load().unwrap_or_default();
        let editor = crate::fileopen::resolve_editor_from_env(config.general.editor.as_deref());
        let reference = crate::fileopen::FileRef {
            path: path.clone(),
            line: *line,
        };
        let args = editor.for_file(&reference);
        guard.restore();
        let _ = stdout().flush();
        let status = std::process::Command::new(&editor.program)
            .args(&args)
            .current_dir(&state.cwd)
            .status();
        guard.resume()?;
        let _ = terminal.clear();
        match status {
            Ok(status) if !status.success() => {
                state.apply(Event::App(AppEvent::Info(format!(
                    "editor exited with status {status}"
                ))));
            }
            Err(err) => {
                state.apply(Event::App(AppEvent::Info(format!(
                    "failed to launch {}: {err}",
                    editor.program
                ))));
            }
            _ => {}
        }
    }
    Ok(())
}

fn apply_config_watch(
    state: &mut TuiState,
    backends: &mut HashMap<u64, Backend>,
    watcher: &mut tipple_config::ConfigWatcher,
    watched: &mut tipple_config::Config,
) {
    match watcher.poll() {
        tipple_config::ReloadOutcome::Unchanged => {}
        tipple_config::ReloadOutcome::Reloaded(loaded) => {
            let config = loaded.config;
            if config.general.theme != watched.general.theme {
                state.set_theme(&config.general.theme);
            }
            if config.keys != watched.keys {
                state.keymap = crate::keymap::Keymap::from_config(&config.keys);
                for warning in state.keymap.warnings.clone() {
                    state.messages.push(crate::state::Message::new(
                        crate::state::Role::System,
                        format!("keybinding warning: {warning}"),
                    ));
                }
            }
            for backend in backends.values_mut() {
                backend.reload_config(&config);
            }
            *watched = config;
            state.apply(Event::App(AppEvent::Info("config reloaded".to_string())));
        }
        tipple_config::ReloadOutcome::Invalid(message) => {
            state.apply(Event::App(AppEvent::Info(format!(
                "config reload failed: {message}"
            ))));
        }
    }
}

fn event_loop(terminal: &mut TermBackend, guard: &mut TerminalGuard) -> io::Result<()> {
    let prefs = load_prefs();
    let mut state = TuiState::new();
    state.sidebar_width = prefs.sidebar_width;
    state.mouse_enabled = prefs.mouse_enabled;
    state.reduced_motion = prefs.reduced_motion;
    state.wrap = prefs.wrap_enabled;
    state.notify = prefs.notify_enabled;
    state.notify_sound = prefs.notify_sound;
    state.notify_command = prefs.notify_command.clone();
    let terminal_animations = std::io::stdout().is_terminal()
        && std::env::var("TERM")
            .map(|value| value != "dumb")
            .unwrap_or(true);
    if !terminal_animations {
        state.reduced_motion = true;
    }
    if let Some(theme) = initial_theme() {
        state.set_theme(&theme);
    }
    let mut update_rx: Option<std::sync::mpsc::Receiver<AppEvent>> = None;
    let update_config = tipple_config::load().unwrap_or_default();
    let mut config_watcher = tipple_config::ConfigWatcher::new();
    let mut watched_config = config_watcher.current().clone();
    let mut last_config_poll = Instant::now();
    state.keymap = crate::keymap::Keymap::from_config(&update_config.keys);
    for warning in state.keymap.warnings.clone() {
        state.messages.push(crate::state::Message::new(
            crate::state::Role::System,
            format!("keybinding warning: {warning}"),
        ));
    }
    if update_config.general.check_for_updates && !tipple_config::offline_mode(&update_config) {
        let state_dir = tipple_config::paths().state_dir;
        let current = tipple_core::VERSION;
        let now = crate::update::now_millis();
        match crate::update::load_cache(&state_dir) {
            Some(cache) if crate::update::is_fresh(&cache, now) => {
                if let Some(notice) = crate::update::notice_for(&cache, current) {
                    state.apply(Event::App(AppEvent::UpdateAvailable(notice)));
                }
            }
            cached => {
                if let Some(notice) = cached
                    .as_ref()
                    .and_then(|cache| crate::update::notice_for(cache, current))
                {
                    state.apply(Event::App(AppEvent::UpdateAvailable(notice)));
                }
                let (tx, rx) = std::sync::mpsc::channel();
                update_rx = Some(rx);
                let channel =
                    tipple_updater::UpdateChannel::parse(&update_config.general.update_channel)
                        .unwrap_or(tipple_updater::UpdateChannel::Stable);
                std::thread::spawn(move || {
                    match crate::update::check_for_update(current, channel) {
                        Ok(cache) => {
                            let notice = crate::update::notice_for(&cache, current);
                            let _ = crate::update::save_cache(&state_dir, &cache);
                            if let Some(notice) = notice {
                                let _ = tx.send(AppEvent::UpdateAvailable(notice));
                            }
                        }
                        Err(_) => {
                            let cache = crate::update::UpdateCache {
                                checked_at: crate::update::now_millis(),
                                latest: None,
                            };
                            let _ = crate::update::save_cache(&state_dir, &cache);
                        }
                    }
                });
            }
        }
    }
    let mut mouse_captured = true;
    let (search_tx, search_rx) = std::sync::mpsc::channel::<AppEvent>();
    let mut backends: HashMap<u64, Backend> = HashMap::new();
    sync_backends(&state, &mut backends);
    {
        let active_id = state.active_tab_id();
        if let Some(backend) = backends.get_mut(&active_id) {
            let _ = backend.drain(&mut state);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let (files, diff) = crate::workspace::scan(&cwd);
        state.apply(Event::App(AppEvent::FilesUpdated(files)));
        state.apply(Event::App(AppEvent::DiffUpdated(diff)));
        state.apply(Event::App(AppEvent::WorkspaceFiles(
            crate::workspace::find_files(&cwd, crate::workspace::MAX_WORKSPACE_FILES),
        )));
        let context = crate::workspace::git_context(&cwd);
        state.apply(Event::App(AppEvent::GitContext {
            cwd: cwd.display().to_string(),
            branch: context.branch,
            dirty: context.dirty,
        }));
        state.memory_entries = crate::memory::load_entries(&state.cwd);
        state.refresh_file_links();
    }
    refresh_jobs(&mut state);
    let mut last_jobs_refresh = Instant::now();
    let mut last = Instant::now();
    let mut last_title = String::new();
    loop {
        terminal.draw(|frame| ui::draw(frame, &mut state))?;
        terminal.sync_graphics(state.image_placement.as_ref())?;
        let title = state.terminal_title();
        if title != last_title {
            let mut out = stdout();
            let _ = out.write_all(osc_title_sequence(&title).as_bytes());
            let _ = out.flush();
            last_title = title;
        }
        let timeout = Duration::from_millis(state.frame_timeout_ms());
        if ct_event::poll(timeout)? {
            match ct_event::read()? {
                CtEvent::Key(key) if key.kind == KeyEventKind::Press => {
                    let effects = drive(&mut state, &mut backends, Event::Key(key));
                    handle_open_effects(&effects, &mut state, terminal, guard)?;
                }
                CtEvent::Mouse(mouse) => {
                    let effects = drive(&mut state, &mut backends, Event::Mouse(mouse));
                    handle_open_effects(&effects, &mut state, terminal, guard)?;
                }
                CtEvent::Resize(width, height) => {
                    let effects = drive(&mut state, &mut backends, Event::Resize(width, height));
                    handle_open_effects(&effects, &mut state, terminal, guard)?;
                }
                CtEvent::Paste(text) => {
                    let effects = drive(&mut state, &mut backends, Event::Paste(text));
                    handle_open_effects(&effects, &mut state, terminal, guard)?;
                }
                CtEvent::FocusGained => {
                    let effects = drive(&mut state, &mut backends, Event::Focus(true));
                    handle_open_effects(&effects, &mut state, terminal, guard)?;
                }
                CtEvent::FocusLost => {
                    let effects = drive(&mut state, &mut backends, Event::Focus(false));
                    handle_open_effects(&effects, &mut state, terminal, guard)?;
                }
                _ => {}
            }
        }
        sync_backends(&state, &mut backends);
        let active_id = state.active_tab_id();
        let drained = if let Some(backend) = backends.get_mut(&active_id) {
            backend.drain(&mut state)
        } else {
            false
        };
        if drained && state.tab == SideTab::Usage && state.sidebar_open {
            refresh_usage(&mut state);
        }
        drain_background_tabs(&mut state, &mut backends);
        if let Some(rx) = &update_rx {
            while let Ok(event) = rx.try_recv() {
                state.apply(Event::App(event));
            }
        }
        let now = Instant::now();
        let dt = now.duration_since(last).as_millis() as u64;
        last = now;
        if now.duration_since(last_jobs_refresh) >= Duration::from_millis(1000) {
            last_jobs_refresh = now;
            refresh_jobs(&mut state);
        }
        if last_config_poll.elapsed() >= Duration::from_millis(750) {
            last_config_poll = Instant::now();
            apply_config_watch(
                &mut state,
                &mut backends,
                &mut config_watcher,
                &mut watched_config,
            );
        }
        if dt > 0 {
            let active_id = state.active_tab_id();
            if let Some(backend) = backends.get_mut(&active_id) {
                backend.tick(&mut state, dt);
            }
        }
        sync_backends(&state, &mut backends);
        drain_background_tabs(&mut state, &mut backends);
        if let Some(request) = state.take_search_request() {
            let tx = search_tx.clone();
            std::thread::spawn(move || {
                let cwd = std::path::Path::new(&request.cwd);
                let output = if request.semantic {
                    crate::search::search_semantic(cwd, &request.query, request.limit)
                } else {
                    crate::search::search_workspace(
                        cwd,
                        &request.query,
                        &request.include_glob,
                        request.case_sensitive,
                        request.limit,
                    )
                };
                let _ = tx.send(AppEvent::SearchResults {
                    seq: request.seq,
                    output,
                });
            });
        }
        while let Ok(event) = search_rx.try_recv() {
            state.apply(Event::App(event));
        }
        if mouse_captured != state.mouse_enabled {
            let mut out = stdout();
            let sequence = if state.mouse_enabled {
                tipple_term::ENABLE_MOUSE
            } else {
                tipple_term::DISABLE_MOUSE
            };
            let _ = out.write_all(sequence.as_bytes());
            let _ = out.flush();
            mouse_captured = state.mouse_enabled;
        }
        if let Some(text) = state.take_clipboard() {
            let mut out = stdout();
            let _ = out.write_all(osc52_sequence(&text).as_bytes());
            let _ = out.flush();
        }
        if let Some(text) = state.take_completion_notice() {
            let mut out = stdout();
            if state.notify_sound {
                let _ = out.write_all(b"\x07");
            }
            let _ = out.write_all(osc_notify_sequence(&text).as_bytes());
            let _ = out.flush();
            run_notify_command(&state.notify_command, &text);
        }
        if state.prefs_dirty {
            let prefs = TuiPrefs {
                sidebar_width: state.sidebar_width,
                mouse_enabled: state.mouse_enabled,
                reduced_motion: state.reduced_motion,
                wrap_enabled: state.wrap,
                notify_enabled: state.notify,
                notify_sound: state.notify_sound,
                notify_command: state.notify_command.clone(),
            };
            let _ = save_prefs(&prefs);
            state.prefs_dirty = false;
        }
        if state.quit {
            for (_, mut backend) in backends.drain() {
                backend.shutdown();
            }
            let mut out = stdout();
            let _ = out.write_all(b"\x1b]2;\x07");
            let _ = out.flush();
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppEvent, ApprovalDecision, Status};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn full_session_streams_greeting_then_reply() {
        let mut session = Session::new();
        for _ in 0..100 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.messages.len(), 1);
        assert!(session.state.messages[0].text().contains("Welcome"));

        for ch in "hi".chars() {
            session.apply(key(KeyCode::Char(ch)));
        }
        session.apply(key(KeyCode::Enter));
        for _ in 0..200 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.messages.len(), 4);
        assert_eq!(session.state.messages[3].role, crate::state::Role::Divider);
        assert!(session.state.messages[2].text().contains("mocked plan"));
        assert_eq!(session.state.status, Status::Idle);
    }

    #[test]
    fn escape_interrupts_and_stops_streaming() {
        let mut session = Session::new();
        session.apply(Event::Tick(45));
        for ch in "go".chars() {
            session.apply(key(KeyCode::Char(ch)));
        }
        session.apply(key(KeyCode::Enter));
        session.apply(Event::Tick(60));
        assert!(session.state.is_streaming());
        session.apply(key(KeyCode::Esc));
        assert!(!session.state.is_streaming());
        let before = session.state.last_message().map(|m| m.text());
        for _ in 0..50 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.last_message().map(|m| m.text()), before);
    }

    #[test]
    fn ctrl_c_twice_exits_while_streaming() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(
            crate::state::Role::Assistant,
        )));
        state.apply(Event::App(AppEvent::Delta("partial".to_string())));
        let effects = state.apply(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(effects, vec![Effect::Interrupt]);
        assert!(!state.quit);
        let effects = state.apply(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(effects, vec![Effect::Quit]);
        assert!(state.quit);
    }

    #[test]
    fn approval_overlay_effects_map_to_commands() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::PermissionRequested {
            request_id: 7,
            tool: "shell".to_string(),
            input: "{\"command\":\"ls\"}".to_string(),
        }));
        assert!(state.approval.is_some());
        let effects = state.apply(key(KeyCode::Char('a')));
        assert_eq!(
            effects,
            vec![Effect::Approve {
                request_id: 7,
                decision: ApprovalDecision::AlwaysAllow
            }]
        );
        assert!(state.approval.is_none());
    }

    #[test]
    fn session_picker_enter_emits_resume_effect() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: None,
                model: "m".to_string(),
                messages: 2,
                updated_at: 10,
                tags: Vec::new(),
                pinned: false,
                folder: None,
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::NewSession]);
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::ResumeSession("abc".to_string())]);
    }

    #[test]
    fn osc52_sequence_base64_encodes_text() {
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b"a"), "YQ==");
        assert_eq!(base64_encode(b"ab"), "YWI=");
        let sequence = osc52_sequence("hi");
        assert!(sequence.starts_with("\x1b]52;c;"));
        assert!(sequence.contains("aGk="));
        assert!(sequence.ends_with("\x07"));
    }

    #[test]
    fn notify_command_receives_the_body_through_the_environment() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-tui-notify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("body.log");
        let command = format!(
            "printf '%s|%s' \"$TIPPLETREE_NOTIFY_TITLE\" \"$TIPPLETREE_NOTIFY_BODY\" > {}",
            log.display()
        );
        run_notify_command(&command, "done; $(touch pwned)");
        let mut written = String::new();
        for _ in 0..200 {
            if let Ok(text) = std::fs::read_to_string(&log) {
                written = text;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(written, "Tipple|done; $(touch pwned)");
        assert!(!dir.join("pwned").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn osc_sequences_are_terminal_safe() {
        assert_eq!(
            osc_title_sequence("Tipple · demo"),
            "\x1b]2;Tipple · demo\x07"
        );
        assert_eq!(osc_title_sequence("bad\x07title"), "\x1b]2;badtitle\x07");
        assert_eq!(
            osc_notify_sequence("done; now"),
            "\x1b]777;notify;Tipple;done  now\x07"
        );
    }
}
