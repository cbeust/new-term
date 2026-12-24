    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn extract_visible_lines(terminal: &VtTerminal) -> Vec<String> {
        let mut lines = Vec::with_capacity(usize::from(terminal.rows()));
        for row in 0..terminal.rows() {
            let line: String = terminal
                .viewport_row_cells(row)
                .unwrap_or_default()
                .into_iter()
                .collect();
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    #[test]
    fn vt_render_state_parses_ansi() {
        let mut terminal = VtTerminal::new(40, 5, 100);
        terminal.vt_write(b"\x1b[38;2;255;128;0mHello\x1b[0m VT\r\n");

        let first_cell = &terminal.grid()[alacritty_terminal::index::Line(0)][alacritty_terminal::index::Column(0)];
        assert_eq!(first_cell.c, 'H');
        assert_eq!(
            terminal.resolve_color(first_cell.fg, terminal.colors().background),
            RgbColor {
                r: 255,
                g: 128,
                b: 0
            }
        );

        let lines = extract_visible_lines(&terminal);
        assert_eq!(lines[0], "Hello VT");
    }

    #[test]
    fn bash_pty_roundtrip_through_vt() {
        let mut terminal = VtTerminal::new(80, 24, 100);

        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("spawn bash PTY");
        let writer = pty.writer_handle();
        terminal.on_pty_write(move |data| {
            use std::io::Write;
            if let Ok(mut w) = writer.try_borrow_mut() {
                let _ = w.write_all(data);
                let _ = w.flush();
            }
        });

        pty.write_all(b"echo ALACRITTY_VT_READY\r\nexit\r\n");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut saw_marker = false;
        while Instant::now() < deadline {
            while let Ok(ev) = pty.try_recv() {
                match ev {
                    PtyEvent::Output(bytes) => terminal.vt_write(&bytes),
                    PtyEvent::Exited => break,
                }
            }

            let lines = extract_visible_lines(&terminal);
            if lines.iter().any(|l| l.contains("ALACRITTY_VT_READY")) {
                saw_marker = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        assert!(saw_marker, "did not observe ALACRITTY_VT_READY in bash PTY output");
    }

    #[test]
    fn command_block_alternating_and_separators() {
        let resolved = vec![
            ResolvedBlock {
                start_y: 0,
                id: 0,
                command: "echo zero".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
            ResolvedBlock {
                start_y: 3,
                id: 1,
                command: "echo one".to_string(),
                cwd: PathBuf::from("."),
                failed: true,
            },
            ResolvedBlock {
                start_y: 6,
                id: 2,
                command: "echo two".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
        ];
        // Command 0 (even): header on row 0 (no previous block)
        assert_eq!(
            row_block_info(&resolved, 0, 8, 0),
            RowBlockInfo {
                block_id: Some(0),
                prev_block_id: None,
                header_command: Some("echo zero"),
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 2, 8, 0),
            RowBlockInfo {
                block_id: Some(0),
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        // Command 1 (odd, failed): header at row 3, prev block 0
        assert_eq!(
            row_block_info(&resolved, 3, 8, 0),
            RowBlockInfo {
                block_id: Some(1),
                prev_block_id: Some(0),
                header_command: Some("echo one"),
                failed: true,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 5, 8, 0),
            RowBlockInfo {
                block_id: Some(1),
                prev_block_id: None,
                header_command: None,
                failed: true,
            }
        );
        // Command 2 (even): header at row 6, prev block 1
        assert_eq!(
            row_block_info(&resolved, 6, 8, 0),
            RowBlockInfo {
                block_id: Some(2),
                prev_block_id: Some(1),
                header_command: Some("echo two"),
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 7, 8, 0),
            RowBlockInfo {
                block_id: Some(2),
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        // Empty trailing rows below last_output_screen_y (with cursor_x == 0)
        assert_eq!(
            row_block_info(&resolved, 8, 8, 0),
            RowBlockInfo {
                block_id: None,
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 9, 8, 0),
            RowBlockInfo {
                block_id: None,
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );

        // Pruned scrollback preserves parity of rows before the oldest surviving block
        let pruned = vec![
            ResolvedBlock {
                start_y: 5,
                id: 3,
                command: "echo three".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
            ResolvedBlock {
                start_y: 8,
                id: 4,
                command: "echo four".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
        ];
        assert_eq!(
            row_block_info(&pruned, 2, 10, 0),
            RowBlockInfo {
                block_id: Some(2),
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&pruned, 5, 10, 0),
            RowBlockInfo {
                block_id: Some(3),
                prev_block_id: Some(2),
                header_command: Some("echo three"),
                failed: false,
            }
        );
    }

    #[test]
    fn command_blocks_track_across_scrollback() {
        let mut terminal = VtTerminal::new(40, 5, 100);
        let mut blocks = CommandBlocks::default();

        blocks.record_start(&terminal, "cmd0", PathBuf::from("."));
        terminal.vt_write(b"cmd0 line1\r\ncmd0 line2\r\n");
        blocks.finish_active_block(0);

        blocks.record_start(&terminal, "cmd1", PathBuf::from("."));
        terminal.vt_write(b"cmd1 line1\r\ncmd1 line2\r\ncmd1 line3\r\n");
        blocks.finish_active_block(1);
        // Subsequent stray 0 exit code does not clear cmd1's failed flag.
        blocks.finish_active_block(0);

        blocks.record_start(&terminal, "cmd2", PathBuf::from("."));
        terminal.vt_write(b"cmd2 line1\r\ncmd2 line2\r\ncmd2 line3\r\n");
        blocks.finish_active_block(0);

        let resolved = blocks.resolve();
        assert_eq!(
            resolved,
            vec![
                ResolvedBlock {
                    start_y: 0,
                    id: 0,
                    command: "cmd0".to_string(),
                    cwd: PathBuf::from("."),
                    failed: false,
                },
                ResolvedBlock {
                    start_y: 2,
                    id: 1,
                    command: "cmd1".to_string(),
                    cwd: PathBuf::from("."),
                    failed: true,
                },
                ResolvedBlock {
                    start_y: 5,
                    id: 2,
                    command: "cmd2".to_string(),
                    cwd: PathBuf::from("."),
                    failed: false,
                },
            ]
        );
    }

    #[test]
    fn history_selection_scrolls_terminal_to_command_output() {
        let mut terminal = VtTerminal::new(40, 5, 100);
        let mut blocks = CommandBlocks::default();

        blocks.record_start(&terminal, "first_cmd", PathBuf::from("."));
        terminal.vt_write(b"first_cmd\r\nout1\r\nout2\r\nout3\r\n");

        blocks.record_start(&terminal, "second_cmd", PathBuf::from("."));
        terminal.vt_write(b"second_cmd\r\nout4\r\nout5\r\nout6\r\n");

        blocks.record_start(&terminal, "third_cmd", PathBuf::from("."));
        terminal.vt_write(b"third_cmd\r\nout7\r\nout8\r\nout9\r\n");

        let resolved = blocks.resolve();
        assert_eq!(resolved.len(), 3);
        let first_y = resolved[0].start_y;
        let second_y = resolved[1].start_y;
        assert!(terminal.viewport_top_y() > first_y);

        // Selecting the first command scrolls the viewport up to its start row.
        scroll_terminal_to_screen_y(&mut terminal, first_y);
        assert_eq!(terminal.viewport_top_y(), first_y);

        // Moving to the second command scrolls down to its start row.
        scroll_terminal_to_screen_y(&mut terminal, second_y);
        assert_eq!(terminal.viewport_top_y(), second_y);
    }

    #[test]
    fn truncate_command_label_handles_short_and_long() {
        assert_eq!(truncate_command_label("ls -la", 6), "ls -la");
        assert_eq!(truncate_command_label("  ls -la  ", 10), "ls -la");
        assert_eq!(truncate_command_label("cargo test --release", 10), "cargo tes…");
        assert_eq!(truncate_command_label("cargo", 1), "…");
        assert_eq!(truncate_command_label("cargo", 0), "");
    }

    #[test]
    fn pty_streams_progressive_chunks_and_coalesces_wakes() {
        let mut terminal = VtTerminal::new(80, 24, 100);

        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake_counter = Arc::clone(&wake_count);
        let pty = PtySession::spawn(80, 24, 9, 18, move || {
            wake_counter.fetch_add(1, Ordering::SeqCst);
        })
        .expect("spawn bash PTY");

        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            });

        pty.write_all(b"for i in 1 2 3; do echo PROG_$i; sleep 0.15; done; exit\r");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut first_prog_1: Option<Instant> = None;
        let mut first_prog_3: Option<Instant> = None;
        let mut batches_with_output = 0usize;
        let mut exited = false;

        while Instant::now() < deadline {
            let mut got = false;
            while let Ok(ev) = pty.try_recv() {
                match ev {
                    PtyEvent::Output(bytes) => {
                        terminal.vt_write(&bytes);
                        got = true;
                    }
                    PtyEvent::Exited => {
                        exited = true;
                        break;
                    }
                }
            }
            let _ = pty.release_wake_and_should_rewake();

            if got {
                batches_with_output += 1;
                let lines = extract_visible_lines(&terminal);
                if first_prog_1.is_none() && lines.iter().any(|l| l.contains("PROG_1")) {
                    first_prog_1 = Some(Instant::now());
                }
                if first_prog_3.is_none() && lines.iter().any(|l| l.contains("PROG_3")) {
                    first_prog_3 = Some(Instant::now());
                }
            }

            if exited && first_prog_3.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        let t1 = first_prog_1.expect("should observe PROG_1 progressively");
        let t3 = first_prog_3.expect("should observe PROG_3 progressively");
        assert!(exited, "bash process should exit cleanly");
        assert!(
            batches_with_output >= 2,
            "expected progressive batches, got {batches_with_output}"
        );
        assert!(
            t3.saturating_duration_since(t1) >= Duration::from_millis(100),
            "PROG_1 and PROG_3 arrived together instead of progressively"
        );
        assert!(
            wake_count.load(Ordering::SeqCst) >= 1,
            "expected at least one coalesced wake notification"
        );
    }

    #[test]
    fn bash_tab_completion_shows_candidates_and_completes() {
        let mut terminal = VtTerminal::new(80, 24, 100);

        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("spawn bash PTY");
        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            });

        // Wait until bash finishes initialization (indicated by OSC 7 pwd).
        let init_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < init_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    terminal.vt_write(&bytes);
                }
            }
            if !terminal.pwd().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        // Test 1: unique completion ("Cargo.t" -> "Cargo.toml").
        pty.write_all(b"ls Cargo.t\t");
        let comp_deadline = Instant::now() + Duration::from_secs(5);
        let mut completed_line = String::new();
        while Instant::now() < comp_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    terminal.vt_write(&bytes);
                }
            }
            if let Some((line, _)) = extract_active_line(&terminal)
                && line.contains("Cargo.toml")
            {
                completed_line = line;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            completed_line.contains("Cargo.toml"),
            "expected Tab completion to Cargo.toml, active line was {completed_line:?}"
        );

        // Test 2: ambiguous completion ("src/" -> shows main.rs, pty.rs, etc.).
        pty.write_all(b"\x01\x0bls src/\t");
        let cand_deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_candidates = false;
        while Instant::now() < cand_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    terminal.vt_write(&bytes);
                }
            }
            let lines = extract_visible_lines(&terminal);
            let joined = lines.join("\n");
            if joined.contains("main.rs") && joined.contains("pty.rs") {
                saw_candidates = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            saw_candidates,
            "expected Tab on 'ls src/' to list completion candidates in output area"
        );

        pty.write_all(b"\x03exit\r");
    }

    #[test]
    fn osc_prompt_tracker_detects_split_sequences() {
        let mut tracker = OscPromptTracker::default();

        // 1-byte chunk splits across BEL and ST terminators.
        let mut signals = Vec::new();
        let mut exit_codes = Vec::new();
        for &b in b"hello\x1b]133;C\x07world\x1b]133;D;42\x1b\\\x1b]7;file://host/dir\x07\x1b]133;A\x1b\\" {
            let batch = tracker.feed(&[b]);
            if let Some(sig) = batch.prompt_signal {
                signals.push(sig);
            }
            if let Some(code) = batch.exit_code {
                exit_codes.push(code);
            }
        }
        assert_eq!(
            signals,
            vec![
                PromptSignal::CommandStarted,
                PromptSignal::PromptReady,
                PromptSignal::PromptReady,
                PromptSignal::PromptReady,
            ]
        );
        assert_eq!(exit_codes, vec![42]);

        // Same-chunk start + finish preserves exit code even when followed by OSC 7 and 133;A.
        let batch = tracker.feed(b"\x1b]133;C\x07fast\x1b]133;D;2\x07\x1b]7;file://h/d\x07\x1b]133;A\x07");
        assert_eq!(batch.prompt_signal, Some(PromptSignal::PromptReady));
        assert_eq!(batch.exit_code, Some(2));
    }

    #[test]
    fn bash_command_running_state_tracks_execution_lifecycle() {
        let mut terminal = VtTerminal::new(80, 24, 100);
        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("failed to spawn bash PTY");
        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            });
        let mut tracker = OscPromptTracker::default();
        let mut raw_init = Vec::new();

        // Wait for initial prompt readiness.
        let init_deadline = Instant::now() + Duration::from_secs(6);
        let mut initial_ready = false;
        while Instant::now() < init_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    raw_init.extend_from_slice(&bytes);
                    if matches!(
                        tracker.feed(&bytes).prompt_signal,
                        Some(PromptSignal::PromptReady)
                    ) {
                        initial_ready = true;
                    }
                    terminal.vt_write(&bytes);
                }
            }
            if initial_ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            initial_ready,
            "expected initial PromptReady from bash; pwd={:?}; raw={:?}",
            terminal.pwd(),
            String::from_utf8_lossy(&raw_init)
        );

        // Run a command that does not change PWD and wait for output + PromptReady.
        pty.write_all(b"sleep 0.35; echo RUN_DONE_42\r");
        let cmd_deadline = Instant::now() + Duration::from_secs(6);
        let mut saw_output = false;
        let mut ready_after_output = false;
        while Instant::now() < cmd_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    let batch = tracker.feed(&bytes);
                    terminal.vt_write(&bytes);
                    if !saw_output {
                        let lines = extract_visible_lines(&terminal);
                        if lines.iter().any(|l| l.contains("RUN_DONE_42")) {
                            saw_output = true;
                        }
                    }
                    if saw_output && matches!(batch.prompt_signal, Some(PromptSignal::PromptReady))
                    {
                        ready_after_output = true;
                    }
                }
            }
            if saw_output && ready_after_output {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert!(saw_output, "expected RUN_DONE_42 output from bash");
        assert!(
            ready_after_output,
            "expected PromptReady signal after command finished without cd"
        );
        pty.write_all(b"exit\r");
    }

    #[test]
    fn bash_nonzero_exit_code_marks_command_block_failed() {
        let mut terminal = VtTerminal::new(80, 24, 100);
        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("spawn bash PTY");
        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            });
        let mut tracker = OscPromptTracker::default();
        let mut blocks = CommandBlocks::default();

        // Wait for initial prompt readiness.
        let init_deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < init_deadline {
            let mut ready = false;
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    if matches!(tracker.feed(&bytes).prompt_signal, Some(PromptSignal::PromptReady)) {
                        ready = true;
                    }
                    terminal.vt_write(&bytes);
                }
            }
            if ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        // Run a failing command and verify its exit code marks the block as failed.
        blocks.record_start(&terminal, "false", PathBuf::from("."));
        pty.write_all(b"false\r");
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut observed_code = None;
        while Instant::now() < deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    let batch = tracker.feed(&bytes);
                    if let Some(code) = batch.exit_code {
                        blocks.finish_active_block(code);
                        observed_code = Some(code);
                    }
                    terminal.vt_write(&bytes);
                }
            }
            if observed_code.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert_eq!(observed_code, Some(1));
        let resolved = blocks.resolve();
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].failed, "expected failed block for exit code 1");
        pty.write_all(b"exit\r");
    }

    #[test]
    fn new_tab_spawns_pty_in_same_directory() {
        let sub_dir = std::env::current_dir().unwrap().join("src");
        assert!(sub_dir.is_dir());

        let mut tab = TerminalTab::new(1, 80, 24, sub_dir.clone(), None, Some(config::DEFAULT_BASH_SHELL_ID), tab_bar::ShellIcon::Bash).unwrap();
        assert_eq!(tab.current_cwd(), sub_dir);
        assert_eq!(tab.tab_title(), "src");

        let pty = PtySession::spawn_in_dir(80, 24, 9, 18, Some(&sub_dir), || {})
            .expect("spawn bash PTY in subdirectory");
        let writer = pty.writer_handle();
        tab.terminal
            .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            });

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut observed_pwd = String::new();
        while Instant::now() < deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    tab.terminal.vt_write(&bytes);
                }
            }
            let pwd = tab.terminal.pwd(); if !pwd.is_empty()
                && !pwd.is_empty()
            {
                observed_pwd = pwd.to_owned();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert!(
            observed_pwd.ends_with("/src"),
            "expected new tab PTY to start in src directory, got OSC 7 pwd={observed_pwd:?}"
        );
        pty.write_all(b"exit\r");
    }

    #[test]
    fn session_config_saves_and_restores_multiple_tabs_and_cwds() {
        let root_dir = std::env::current_dir().unwrap();
        let src_dir = root_dir.join("src");
        let docs_dir = root_dir.join("docs");
        assert!(src_dir.is_dir() && docs_dir.is_dir());

        let saved = config::Config {
            font_size: 17.0,
            tabs: vec![
                config::TabConfig {
                    cwd: root_dir.to_string_lossy().into_owned(),
                    title: None,
                    shell_id: Some(config::DEFAULT_BASH_SHELL_ID),
                    saved_output: None,
                },
                config::TabConfig {
                    cwd: src_dir.to_string_lossy().into_owned(),
                    title: Some("Backend".to_string()),
                    shell_id: Some(config::DEFAULT_BASH_SHELL_ID),
                    saved_output: None,
                },
                config::TabConfig {
                    cwd: docs_dir.to_string_lossy().into_owned(),
                    title: Some("Docs".to_string()),
                    shell_id: Some(config::DEFAULT_BASH_SHELL_ID),
                    saved_output: None,
                },
            ],
            active_tab: 2,
            ..config::Config::default()
        };

        let mut core = TerminalCore::new_with_config(saved.clone(), false).unwrap();
        assert_eq!(core.tabs.len(), 3);
        assert_eq!(core.active_tab, 2);
        assert_eq!(core.base_font_size, 17.0);
        assert_eq!(core.tabs[0].current_cwd(), root_dir);
        assert_eq!(core.tabs[1].current_cwd(), src_dir);
        assert_eq!(core.tabs[2].current_cwd(), docs_dir);
        assert_eq!(core.tabs[0].tab_title(), dir_basename(&root_dir));
        assert_eq!(core.tabs[1].tab_title(), "Backend");
        assert_eq!(core.tabs[2].tab_title(), "Docs");

        let snap = core.snapshot_config();
        assert_eq!(snap, saved);

        // Clearing a custom title resets back to the directory basename.
        core.tabs[1].custom_title = None;
        assert_eq!(core.tabs[1].tab_title(), "src");
        assert_eq!(core.snapshot_config().tabs[1].title, None);
    }

    #[test]
    fn session_config_persists_and_restores_tab_shells() {
        let root_dir = std::env::current_dir().unwrap();
        let bash_path = r"C:\Program Files\Git\bin\bash.exe";
        let ps_path = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
        let saved = config::Config {
            font_size: 15.0,
            shells: vec![
                config::ShellConfig {
                    id: 1,
                    name: "bash".to_string(),
                    path: bash_path.to_string(),
                },
                config::ShellConfig {
                    id: 2,
                    name: "PowerShell".to_string(),
                    path: ps_path.to_string(),
                },
            ],
            default_shell: 1,
            tabs: vec![
                config::TabConfig {
                    cwd: root_dir.to_string_lossy().into_owned(),
                    title: None,
                    shell_id: Some(1),
                    saved_output: None,
                },
                config::TabConfig {
                    cwd: root_dir.to_string_lossy().into_owned(),
                    title: None,
                    shell_id: Some(1),
                    saved_output: None,
                },
                config::TabConfig {
                    cwd: root_dir.to_string_lossy().into_owned(),
                    title: None,
                    shell_id: Some(2),
                    saved_output: None,
                },
            ],
            active_tab: 2,
        };

        let core = TerminalCore::new_with_config(saved, false).unwrap();
        assert_eq!(
            core.tabs.iter().map(|t| t.shell_id).collect::<Vec<_>>(),
            vec![Some(1), Some(1), Some(2)]
        );
        assert_eq!(
            core.tabs.iter().map(|t| t.shell_icon).collect::<Vec<_>>(),
            vec![
                tab_bar::ShellIcon::Bash,
                tab_bar::ShellIcon::Bash,
                tab_bar::ShellIcon::PowerShell,
            ]
        );

        let path = std::env::temp_dir().join(format!("newterm-tab-shells-{}.json", std::process::id()));
        core.snapshot_config().save_to(&path).unwrap();
        let reloaded_cfg = config::Config::load_from(&path);
        let _ = std::fs::remove_file(&path);
        let restored = TerminalCore::new_with_config(reloaded_cfg.clone(), false).unwrap();

        assert_eq!(
            restored.tabs.iter().map(|t| t.shell_id).collect::<Vec<_>>(),
            vec![Some(1), Some(1), Some(2)]
        );
        assert_eq!(
            restored.tabs.iter().map(|t| t.shell_icon).collect::<Vec<_>>(),
            vec![
                tab_bar::ShellIcon::Bash,
                tab_bar::ShellIcon::Bash,
                tab_bar::ShellIcon::PowerShell,
            ]
        );
        assert_eq!(
            restored
                .tabs
                .iter()
                .map(|t| reloaded_cfg.shell_path(t.shell_id))
                .collect::<Vec<_>>(),
            vec![
                Some(PathBuf::from(bash_path)),
                Some(PathBuf::from(bash_path)),
                Some(PathBuf::from(ps_path)),
            ]
        );
    }
    #[test]
    fn powershell_tab_uses_powershell_blue_background() {
        let cwd = std::env::current_dir().unwrap();
        let ps_tab = TerminalTab::new(
            0,
            80,
            24,
            cwd.clone(),
            None,
            Some(config::DEFAULT_POWERSHELL_SHELL_ID),
            tab_bar::ShellIcon::PowerShell,
        )
        .unwrap();
        let bash_tab = TerminalTab::new(
            1,
            80,
            24,
            cwd,
            None,
            Some(config::DEFAULT_BASH_SHELL_ID),
            tab_bar::ShellIcon::Bash,
        )
        .unwrap();

        let ps_bg = ps_tab.terminal.colors().background;
        let bash_bg = bash_tab.terminal.colors().background;

        assert_eq!(ps_bg, POWERSHELL_EVEN_BLOCK_BG);
        assert_eq!(bash_bg, EVEN_BLOCK_BG);
        assert_eq!(
            block_bg(Some(0), ps_bg, tab_bar::ShellIcon::PowerShell),
            POWERSHELL_EVEN_BLOCK_BG
        );
        assert_eq!(
            block_bg(Some(1), ps_bg, tab_bar::ShellIcon::PowerShell),
            POWERSHELL_ODD_BLOCK_BG
        );
        assert_eq!(
            block_bg(Some(0), bash_bg, tab_bar::ShellIcon::Bash),
            EVEN_BLOCK_BG
        );
        assert_eq!(
            block_bg(Some(1), bash_bg, tab_bar::ShellIcon::Bash),
            ODD_BLOCK_BG
        );
    }
    #[test]
    fn window_title_includes_crate_version() {
        let ver = env!("CARGO_PKG_VERSION");
        assert_eq!(format_window_title(None), format!("NewTerm v{ver} — bash"));
        assert_eq!(format_window_title(Some("   ")), format!("NewTerm v{ver} — bash"));
        assert_eq!(
            format_window_title(Some("PowerShell")),
            format!("NewTerm v{ver} — PowerShell")
        );
    }
    #[test]
    fn session_config_saves_and_restores_tab_output_4kb() {
        let root_dir = std::env::current_dir().unwrap();
        let initial = config::Config {
            font_size: 15.0,
            tabs: vec![
                config::TabConfig {
                    cwd: root_dir.to_string_lossy().into_owned(),
                    title: Some("tab1".to_string()),
                    shell_id: Some(config::DEFAULT_BASH_SHELL_ID),
                    saved_output: None,
                },
                config::TabConfig {
                    cwd: root_dir.to_string_lossy().into_owned(),
                    title: Some("tab2".to_string()),
                    shell_id: Some(config::DEFAULT_POWERSHELL_SHELL_ID),
                    saved_output: None,
                },
            ],
            active_tab: 1,
            ..config::Config::default()
        };

        let mut core = TerminalCore::new_with_config(initial, false).unwrap();
        for i in 0..160 {
            let line = format!("tab1-line-{i:03} {}\r\n", "a".repeat(35));
            core.tabs[0].terminal.vt_write(line.as_bytes());
        }
        core.tabs[1].terminal.vt_write(b"PS> Get-Date\r\nWednesday\r\n");

        let path = std::env::temp_dir()
            .join(format!("newterm-saved-output-{}.json", std::process::id()));
        core.snapshot_config().save_to(&path).unwrap();
        let reloaded_cfg = config::Config::load_from(&path);
        let _ = std::fs::remove_file(&path);

        let tab1_saved = reloaded_cfg.tabs[0].saved_output.as_deref().expect("tab1 saved output");
        assert!(tab1_saved.len() <= config::MAX_SAVED_TAB_BYTES);
        assert!(tab1_saved.contains("tab1-line-159"));
        assert!(!tab1_saved.contains("tab1-line-000"));

        let tab2_saved = reloaded_cfg.tabs[1].saved_output.as_deref().expect("tab2 saved output");
        assert!(tab2_saved.contains("PS> Get-Date"));
        assert!(tab2_saved.contains("Wednesday"));

        let restored = TerminalCore::new_with_config(reloaded_cfg, false).unwrap();
        let tab1_lines = extract_visible_lines(&restored.tabs[0].terminal);
        assert!(
            tab1_lines.iter().any(|l| l.contains("tab1-line-159")),
            "expected tab1 restored output, got: {tab1_lines:?}"
        );
        let tab2_lines = extract_visible_lines(&restored.tabs[1].terminal);
        assert!(
            tab2_lines.iter().any(|l| l.contains("PS> Get-Date"))
                && tab2_lines.iter().any(|l| l.contains("Wednesday")),
            "expected tab2 restored output, got: {tab2_lines:?}"
        );
    }
    #[test]
    fn load_window_icon_decodes_embedded_png() {
        let (w, h, rgba) = load_window_icon().expect("embedded icon.png should decode");
        assert_eq!(w, 512);
        assert_eq!(h, 512);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        // Corner pixel should be transparent and center pixel opaque.
        assert_eq!(rgba[3], 0, "top-left corner should be transparent");
        let center_alpha = rgba[((256 * 512 + 256) * 4 + 3) as usize];
        assert_eq!(center_alpha, 255, "center pixel should be opaque");
    }

    #[test]
    fn hover_resolves_clickable_directory_in_viewport() {
        let mut core = TerminalCore::new().unwrap();
        let cwd = core.active().current_cwd();
        let tab = core.active_mut();
        tab.blocks.record_start(&tab.terminal, "ls -la", cwd);
        tab.terminal
            .vt_write(b"ls -la\r\ndrwxr-xr-x 1 user 0 Nov 25 17:32 src\r\n-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml\r\n");

        let bounds = BoundingBox::from_min_max(0.0, 0.0, 900.0, 500.0);
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);

        // Row 0 is the command header -> not clickable.
        assert!(core.resolve_hover(bounds, 1.0, cell_w * 1.0, cell_h * 0.5).is_none());

        // Row 1 ends with "src" at columns 33..36 -> clickable directory.
        let hover = core
            .resolve_hover(bounds, 1.0, cell_w * 34.5, cell_h * 1.5)
            .expect("hovering over 'src' should resolve");
        assert_eq!(hover.row, 1);
        assert_eq!(hover.start_col, 33);
        assert_eq!(hover.end_col, 36);
        assert_eq!(
            hover.action,
            click_action::ClickAction::RunCommand("cd src".to_owned())
        );

        // Row 2 ends with "Cargo.toml" (a text file) -> clickable to open sidebar.
        let file_hover = core
            .resolve_hover(bounds, 1.0, cell_w * 38.0, cell_h * 2.5)
            .expect("hovering over 'Cargo.toml' should resolve");
        assert_eq!(file_hover.row, 2);
        assert_eq!(
            file_hover.action,
            click_action::ClickAction::OpenSidebar {
                path: core.active().current_cwd().join("Cargo.toml"),
                kind: click_action::SidebarKind::Text,
            }
        );

        // Non-existent token ("drwxr-xr-x") is not clickable.
        assert!(
            core.resolve_hover(bounds, 1.0, cell_w * 2.0, cell_h * 1.5)
                .is_none()
        );
    }

    #[test]
    fn hover_resolves_clickable_url_in_viewport() {
        let mut core = TerminalCore::new().unwrap();
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        let bounds = BoundingBox {
            x: 0.0,
            y: 0.0,
            w: 80.0 * cell_w,
            h: 10.0 * cell_h,
        };
        core.resize_to_bounds(bounds.w, bounds.h, cell_w, cell_h);

        let url = "https://github.com/cbeust/new-term";
        let line = format!("Visit {url}.\r\n");
        core.active_mut().terminal.vt_write(line.as_bytes());

        let hover = core
            .resolve_hover(bounds, 1.0, cell_w * 10.5, cell_h * 0.5)
            .expect("hovering over URL should resolve");
        assert_eq!(hover.row, 0);
        assert_eq!(hover.start_col, 6);
        assert_eq!(hover.end_col, (6 + url.len()) as u16);
        assert_eq!(hover.action, click_action::ClickAction::OpenUrl(url.to_owned()));

        // Plain word "Visit" is not clickable.
        assert!(core.resolve_hover(bounds, 1.0, cell_w * 1.5, cell_h * 0.5).is_none());
    }

    #[test]
    fn resolve_file_at_cursor_resolves_files_and_ignores_headers_and_dirs() {
        let mut core = TerminalCore::new().unwrap();
        let cwd = core.active().current_cwd();
        let tab = core.active_mut();
        tab.blocks.record_start(&tab.terminal, "ls -la", cwd);
        tab.terminal
            .vt_write(b"ls -la\r\ndrwxr-xr-x 1 user 0 Nov 25 17:32 src\r\n-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml\r\n");

        let bounds = BoundingBox::from_min_max(0.0, 0.0, 900.0, 500.0);
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);

        // Row 0 is the command header -> None.
        assert!(
            core.resolve_file_at_cursor(bounds, 1.0, cell_w * 1.0, cell_h * 0.5)
                .is_none()
        );

        // Row 1 ends with "src" (directory) -> None.
        assert!(
            core.resolve_file_at_cursor(bounds, 1.0, cell_w * 34.5, cell_h * 1.5)
                .is_none()
        );

        // Row 2 ends with "Cargo.toml" (file) -> resolves.
        let (row, resolved) = core
            .resolve_file_at_cursor(bounds, 1.0, cell_w * 38.0, cell_h * 2.5)
            .expect("right-clicking 'Cargo.toml' should resolve");
        assert_eq!(row, 2);
        assert_eq!(resolved.path, core.active().current_cwd().join("Cargo.toml"));
        assert_eq!(resolved.sidebar_kind, Some(click_action::SidebarKind::Text));
    }

    #[test]
    #[ignore]
    fn generate_readme_screenshots() {
        let out_dir = PathBuf::from("docs").join("screenshots");
        std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");

        let width: i32 = 920;
        let height: i32 = 560;
        let scale: f32 = 1.0;

        let render_png_with_sidebar = |core: &mut TerminalCore,
                                       sidebar: Option<&sidebar::FileSidebarView>,
                                       input_text: &str,
                                       running: bool,
                                       elapsed: f32,
                                       file_name: &str| {
            let mut surface = vg::surfaces::raster_n32_premul((width, height))
                .expect("create Skia raster surface");
            let canvas = surface.canvas();

            let tab_h = 28.0 * scale;
            let div_h = 22.0 * scale;
            let input_h = 42.0 * scale;
            let term_h = height as f32 - tab_h - div_h - input_h;

            let summaries: Vec<tab_bar::TabSummary> = core
                .tabs
                .iter()
                .map(|t| tab_bar::TabSummary {
                    title: t.tab_title(),
                    running: t.command_running,
                    shell_icon: t.shell_icon,
                })
                .collect();
            let tab_bar = tab_bar::TabBarView::new_for_render(summaries, core.active_tab);
            tab_bar.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
                scale,
            );

            let sidebar_w = if sidebar.is_some() {
                (width as f32 * 0.42).round()
            } else {
                0.0
            };
            let term_w = width as f32 - sidebar_w;

            core.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, tab_h, term_w, tab_h + term_h),
                scale,
            );

            if let Some(sb) = sidebar {
                sb.draw_into(
                    canvas,
                    BoundingBox::from_min_max(term_w, tab_h, width as f32, tab_h + term_h),
                    scale,
                );
            }

            let divider = input_bar::PromptDividerView::new_for_render(core.active().prompt_label());
            divider.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, tab_h + term_h, width as f32, tab_h + term_h + div_h),
                scale,
            );

            input_bar::TerminalInputView::draw_snapshot(
                canvas,
                BoundingBox::from_min_max(
                    0.0,
                    tab_h + term_h + div_h,
                    width as f32,
                    height as f32,
                ),
                scale,
                input_text,
                running,
                elapsed,
            );

            let img = surface.image_snapshot();
            let data = img
                .encode(None, vg::EncodedImageFormat::PNG, None)
                .expect("encode PNG");
            std::fs::write(out_dir.join(file_name), data.as_bytes()).expect("write PNG");
        };

        let render_png = |core: &mut TerminalCore,
                          input_text: &str,
                          running: bool,
                          elapsed: f32,
                          file_name: &str| {
            render_png_with_sidebar(core, None, input_text, running, elapsed, file_name);
        };

        let drain_until_ready = |tab: &mut TerminalTab, wait_for_cmd_done: bool| {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut saw_ready = false;
            let mut saw_started = !wait_for_cmd_done;
            while Instant::now() < deadline {
                while let Some(Ok(ev)) = tab.pty.as_ref().map(PtySession::try_recv) {
                    if let PtyEvent::Output(bytes) = ev {
                        let osc = tab.osc_tracker.feed(&bytes);
                        if let Some(code) = osc.exit_code {
                            tab.blocks.finish_active_block(code);
                        }
                        if let Some(sig) = osc.prompt_signal {
                            match sig {
                                PromptSignal::CommandStarted => saw_started = true,
                                PromptSignal::PromptReady if saw_started => saw_ready = true,
                                _ => {}
                            }
                        }
                        tab.terminal.vt_write(&bytes);
                    }
                }
                let pwd = tab.terminal.pwd(); if !pwd.is_empty()
                    && !pwd.is_empty()
                {
                    tab.last_pwd = pwd.to_owned();
                }
                if saw_ready {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        let run_cmd = |core: &mut TerminalCore, cmd: &str| {
            let tab = core.active_mut();
            let cwd = tab.current_cwd();
            tab.blocks.record_start(&tab.terminal, cmd, cwd);
            let mut bytes = cmd.as_bytes().to_vec();
            bytes.push(b'\r');
            tab.write_pty(&bytes);
            drain_until_ready(tab, true);
        };

        let mut core = TerminalCore::new().unwrap();
        let cwd = core.active().current_cwd();
        let pty = PtySession::spawn_in_dir(100, 26, 9, 18, Some(&cwd), || {}).unwrap();
        let writer = pty.writer_handle();
        core.active_mut()
            .terminal
            .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            });
        core.active_mut().pty = Some(pty);
        core.resize_to_bounds(width as f32, 468.0, 9.0, 18.0);
        drain_until_ready(core.active_mut(), false);

        // 1. Overview: alternating command blocks, centered headers, divider + cwd, input bar
        run_cmd(&mut core, "ls -la");
        run_cmd(&mut core, "git log --oneline -n 6");
        render_png(&mut core, "", false, 0.0, "overview-blocks.png");

        // 1b. Ctrl-F search box with highlighted matches
        let active_idx = core.active_tab;
        core.search.open(&core.tabs[active_idx].terminal);
        if let Some(y) = core.search.push_str("Nov 25", &core.tabs[active_idx].terminal) {
            core.scroll_to_search_match(y);
        }
        render_png(&mut core, "", false, 0.0, "search-find.png");
        core.search.close();
        core.active_mut()
            .terminal
            .scroll_viewport(ScrollViewport::Bottom);

        // 1c. Failed command (non-zero exit code) rendered in red
        run_cmd(&mut core, "ls nonexistent_file");
        render_png(&mut core, "", false, 0.0, "error-output.png");

        // 2. Smart TAB completion popup
        let tab_cwd = core.active().current_cwd();
        if let completion::CompletionAction::ShowPopup(mut popup) =
            completion::CompletionPopup::open("ls src/", 7, &tab_cwd)
        {
            popup.move_down();
            core.active_mut().active_popup = Some(ActivePopup::Completion(popup));
        }
        render_png(&mut core, "ls src/", false, 0.0, "tab-completion.png");
        core.active_mut().active_popup = None;

        // 3. Ctrl-H history popup (scrolls to earlier command)
        let entries: Vec<completion::HistoryEntry> = core
            .active_mut()
            .blocks
            .resolve()
            .into_iter()
            .rev()
            .map(|b| completion::HistoryEntry {
                command: b.command,
                start_y: b.start_y,
            })
            .collect();
        if let Some(mut popup) = completion::HistoryPopup::new(entries) {
            popup.move_down();
            if let Some(sel) = popup.selected_entry() {
                core.scroll_to_screen_y(sel.start_y);
            }
            core.active_mut().active_popup = Some(ActivePopup::History(popup));
        }
        render_png(&mut core, "", false, 0.0, "history-popup.png");
        core.active_mut().active_popup = None;
        core.active_mut()
            .terminal
            .scroll_viewport(ScrollViewport::Bottom);

        // 4. Running command spinner
        core.active_mut().command_running = true;
        render_png(&mut core, "", true, 0.28, "running-spinner.png");
        core.active_mut().command_running = false;

        // 5. Multiple tabs (Ctrl-T -> new tab in same directory, then cd src)
        let sub_cwd = core.active().current_cwd();
        let mut tab2 = TerminalTab::new(1, core.cols, core.rows, sub_cwd.clone(), None, Some(config::DEFAULT_BASH_SHELL_ID), tab_bar::ShellIcon::Bash).unwrap();
        let pty2 = PtySession::spawn_in_dir(core.cols, core.rows, 9, 18, Some(&sub_cwd), || {})
            .unwrap();
        let writer2 = pty2.writer_handle();
        tab2.terminal
            .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer2.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            });
        tab2.pty = Some(pty2);
        drain_until_ready(&mut tab2, false);
        core.tabs.push(tab2);
        core.active_tab = 1;
        run_cmd(&mut core, "cd src");
        run_cmd(&mut core, "ls -la");
        render_png(&mut core, "", false, 0.0, "multi-tab.png");

        // 5b. Right-click file context menu on a file in ls -la output
        let full_term_bounds = BoundingBox::from_min_max(0.0, 28.0, width as f32, 496.0);
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        for row in 0..core.rows {
            if let Some(cells) = extract_viewport_row_chars(&core.active().terminal, row) {
                let line_str: String = cells.iter().collect();
                let target_col = line_str.find("main.rs").or_else(|| line_str.find("fonts.rs"));
                if let Some(col) = target_col
                    && let Some((resolved_row, resolved)) = core.resolve_file_at_cursor(
                        full_term_bounds,
                        1.0,
                        (col as f32 + 1.5) * cell_w,
                        28.0 + (row as f32 + 0.5) * cell_h,
                    )
                {
                    let mut menu = file_menu::FileContextMenu::new(
                        resolved.path,
                        resolved.sidebar_kind,
                        (resolved_row, resolved.start_col, resolved.end_col),
                        (resolved.start_col as f32 + 2.0) * cell_w,
                        (resolved_row as f32 + 1.15) * cell_h,
                    );
                    menu.hovered = Some(0);
                    core.file_menu = Some(menu);
                    render_png(&mut core, "", false, 0.0, "file-context-menu.png");
                    core.file_menu = None;
                    break;
                }
            }
        }

        // 6. Clickable text file with syntax-highlighted resizable sidebar
        let fonts_rs = core.active().current_cwd().join("fonts.rs");
        let text_sidebar =
            sidebar::FileSidebarView::new_for_render(&fonts_rs, click_action::SidebarKind::Text);
        // Highlight "fonts.rs" in the terminal output to show hover feedback as well.
        let term_bounds = BoundingBox::from_min_max(0.0, 28.0, (width as f32 * 0.58).round(), 496.0);
        for row in 0..core.rows {
            if let Some(cells) = extract_viewport_row_chars(&core.active().terminal, row) {
                let line_str: String = cells.iter().collect();
                if let Some(col) = line_str.find("fonts.rs") {
                    core.hovered_link = core.resolve_hover(
                        term_bounds,
                        1.0,
                        (col as f32 + 1.5) * cell_w,
                        28.0 + (row as f32 + 0.5) * cell_h,
                    );
                    break;
                }
            }
        }
        render_png_with_sidebar(
            &mut core,
            Some(&text_sidebar),
            "",
            false,
            0.0,
            "sidebar-text.png",
        );
        core.hovered_link = None;

        // 7. Clickable image file (prince-ega.png) in resizable right sidebar
        let home_dir = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        let pics_dir = PathBuf::from(&home_dir).join("rust").join("eighty").join("pics");
        let prince_png = pics_dir.join("prince-ega.png");
        if prince_png.is_file() {
            let mut tab3 = TerminalTab::new(2, core.cols, core.rows, pics_dir.clone(), None, Some(config::DEFAULT_BASH_SHELL_ID), tab_bar::ShellIcon::Bash).unwrap();
            let pty3 =
                PtySession::spawn_in_dir(core.cols, core.rows, 9, 18, Some(&pics_dir), || {})
                    .unwrap();
            let writer3 = pty3.writer_handle();
            tab3.terminal
                .on_pty_write(move |data| {
                use std::io::Write;
                if let Ok(mut w) = writer3.try_borrow_mut() {
                        let _ = w.write_all(data);
                        let _ = w.flush();
                    }
            });
            tab3.pty = Some(pty3);
            drain_until_ready(&mut tab3, false);
            core.tabs.push(tab3);
            core.active_tab = 2;
            run_cmd(&mut core, "ls -la");

            let img_sidebar = sidebar::FileSidebarView::new_for_render(
                &prince_png,
                click_action::SidebarKind::Image,
            );
            for row in 0..core.rows {
                if let Some(cells) = extract_viewport_row_chars(&core.active().terminal, row) {
                    let line_str: String = cells.iter().collect();
                    if let Some(col) = line_str.find("prince-ega.png") {
                        core.hovered_link = core.resolve_hover(
                            term_bounds,
                            1.0,
                            (col as f32 + 1.5) * cell_w,
                            28.0 + (row as f32 + 0.5) * cell_h,
                        );
                        break;
                    }
                }
            }
            render_png_with_sidebar(
                &mut core,
                Some(&img_sidebar),
                "",
                false,
                0.0,
                "sidebar-image.png",
            );
            core.hovered_link = None;
        }

        // 8. Cropped tab title area with right-click Rename context menu
        render_tab_rename_screenshot(&out_dir);

        // 9. Hovering over a clickable URL in terminal output
        render_clickable_url_screenshot(&out_dir);

        // 10. Multi-shell tabs with icons, TUI shell picker, and PowerShell blue theme
        render_multi_shell_screenshots(&out_dir);

        for tab in &core.tabs {
            tab.write_pty(b"exit\r");
        }
    }

    fn render_tab_rename_screenshot(out_dir: &std::path::Path) {
        let width: i32 = 620;
        let height: i32 = 84;
        let scale: f32 = 1.0;
        let tab_h = 28.0 * scale;

        let mut surface = vg::surfaces::raster_n32_premul((width, height))
            .expect("create Skia raster surface");
        let canvas = surface.canvas();

        // Fill terminal area below the tab bar with the standard Catppuccin Mocha background.
        let mut bg_paint = vg::Paint::default();
        bg_paint.set_style(vg::PaintStyle::Fill);
        bg_paint.set_color(vg::Color::from_rgb(
            EVEN_BLOCK_BG.r,
            EVEN_BLOCK_BG.g,
            EVEN_BLOCK_BG.b,
        ));
        canvas.draw_rect(
            vg::Rect::from_xywh(0.0, 0.0, width as f32, height as f32),
            &bg_paint,
        );

        let tabs = vec![
            tab_bar::TabSummary {
                title: "Backend".to_string(),
                running: false,
                shell_icon: tab_bar::ShellIcon::Bash,
            },
            tab_bar::TabSummary {
                title: "src".to_string(),
                running: false,
                shell_icon: tab_bar::ShellIcon::Bash,
            },
            tab_bar::TabSummary {
                title: "docs".to_string(),
                running: false,
                shell_icon: tab_bar::ShellIcon::Bash,
            },
        ];
        let tab_bar = tab_bar::TabBarView::new_for_render(tabs, 1);
        tab_bar.draw_into(
            canvas,
            BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
            scale,
        );

        let ui_font = fonts::UiFont::load();
        let mut menu = tab_bar::TabContextMenu::new(1, 224.0);
        menu.hovered = true;
        menu.draw(
            canvas,
            BoundingBox::from_min_max(0.0, tab_h, width as f32, height as f32),
            scale,
            &ui_font,
        );

        let img = surface.image_snapshot();
        let data = img
            .encode(None, vg::EncodedImageFormat::PNG, None)
            .expect("encode PNG");
        std::fs::write(out_dir.join("tab-rename-menu.png"), data.as_bytes())
            .expect("write PNG");
    }

    #[test]
    #[ignore]
    fn generate_tab_rename_screenshot() {
        let out_dir = PathBuf::from("docs").join("screenshots");
        std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");
        render_tab_rename_screenshot(&out_dir);
    }

    fn render_clickable_url_screenshot(out_dir: &std::path::Path) {
        let width: i32 = 960;
        let height: i32 = 560;
        let scale: f32 = 1.0;
        let tab_h = 28.0 * scale;
        let term_h = 468.0 * scale;
        let div_h = 22.0 * scale;

        let mut core = TerminalCore::new().unwrap();
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        core.resize_to_bounds(width as f32, term_h, cell_w, cell_h);

        let cwd = core.active().current_cwd();
        {
            let tab = core.active_mut();
            tab.blocks.record_start(&tab.terminal, "git remote -v", cwd.clone());
            tab.terminal.vt_write(concat!(
                "git remote -v\r\n",
                "origin  https://github.com/cbeust/new-term.git (fetch)\r\n",
                "origin  https://github.com/cbeust/new-term.git (push)\r\n",
            ).as_bytes());
            tab.blocks.finish_active_block(0);

            tab.blocks.record_start(&tab.terminal, "cargo info NewTerm", cwd);
            tab.terminal.vt_write(concat!(
                "cargo info NewTerm\r\n",
                "\x1b[1;32mNewTerm\x1b[0m \x1b[36m#terminal #emulator #ghostty #vizia #pty\x1b[0m\r\n",
                "A modern, keyboard-first terminal emulator powered by libghostty-vt and Vizia\r\n",
                "\x1b[32mversion:\x1b[0m    0.1.4\r\n",
                "\x1b[32mlicense:\x1b[0m    MIT\r\n",
                "\x1b[32mrepository:\x1b[0m https://github.com/cbeust/new-term\r\n",
                "\x1b[32mcrates.io:\x1b[0m  https://crates.io/crates/NewTerm\r\n",
                "\x1b[32mrust:\x1b[0m       edition 2024\r\n",
            ).as_bytes());
            tab.blocks.finish_active_block(0);
        }

        let term_bounds = BoundingBox::from_min_max(0.0, tab_h, width as f32, tab_h + term_h);
        let target_url = "https://github.com/cbeust/new-term";
        for row in 0..core.rows {
            if let Some(cells) = extract_viewport_row_chars(&core.active().terminal, row) {
                let line_str: String = cells.iter().collect();
                if line_str.starts_with("repository:")
                    && let Some(col) = line_str.find(target_url)
                {
                    core.hovered_link = core.resolve_hover(
                        term_bounds,
                        scale,
                        (col as f32 + 5.0) * cell_w,
                        tab_h + (row as f32 + 0.5) * cell_h,
                    );
                    break;
                }
            }
        }
        assert_eq!(
            core.hovered_link.as_ref().map(|h| &h.action),
            Some(&click_action::ClickAction::OpenUrl(target_url.to_owned())),
            "expected hover to resolve repository URL in screenshot"
        );

        let mut surface = vg::surfaces::raster_n32_premul((width, height))
            .expect("create Skia raster surface");
        let canvas = surface.canvas();

        let summaries = vec![tab_bar::TabSummary {
            title: core.active().tab_title(),
            running: false,
            shell_icon: core.active().shell_icon,
        }];
        let tab_bar = tab_bar::TabBarView::new_for_render(summaries, 0);
        tab_bar.draw_into(
            canvas,
            BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
            scale,
        );

        core.draw_into(canvas, term_bounds, scale);

        let divider = input_bar::PromptDividerView::new_for_render(core.active().prompt_label());
        divider.draw_into(
            canvas,
            BoundingBox::from_min_max(0.0, tab_h + term_h, width as f32, tab_h + term_h + div_h),
            scale,
        );

        input_bar::TerminalInputView::draw_snapshot(
            canvas,
            BoundingBox::from_min_max(
                0.0,
                tab_h + term_h + div_h,
                width as f32,
                height as f32,
            ),
            scale,
            "",
            false,
            0.0,
        );

        let img = surface.image_snapshot();
        let data = img
            .encode(None, vg::EncodedImageFormat::PNG, None)
            .expect("encode PNG");
        std::fs::write(out_dir.join("clickable-url.png"), data.as_bytes()).expect("write PNG");
    }

    #[test]
    #[ignore]
    fn generate_clickable_url_screenshot() {
        let out_dir = PathBuf::from("docs").join("screenshots");
        std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");
        render_clickable_url_screenshot(&out_dir);
    }

    fn render_multi_shell_screenshots(out_dir: &std::path::Path) {
        let save_png = |surface: &mut vg::Surface, name: &str| {
            let img = surface.image_snapshot();
            let data = img
                .encode(None, vg::EncodedImageFormat::PNG, None)
                .expect("encode PNG");
            std::fs::write(out_dir.join(name), data.as_bytes()).expect("write PNG");
        };

        // 1. Cropped tab bar strip showing shell icons (Bash, PowerShell active, Zsh, Fish)
        {
            let width: i32 = 760;
            let height: i32 = 72;
            let scale: f32 = 1.0;
            let tab_h = 28.0 * scale;

            let mut surface = vg::surfaces::raster_n32_premul((width, height))
                .expect("create Skia raster surface");
            let canvas = surface.canvas();

            let mut bg_paint = vg::Paint::default();
            bg_paint.set_style(vg::PaintStyle::Fill);
            bg_paint.set_color(vg::Color::from_rgb(
                POWERSHELL_EVEN_BLOCK_BG.r,
                POWERSHELL_EVEN_BLOCK_BG.g,
                POWERSHELL_EVEN_BLOCK_BG.b,
            ));
            canvas.draw_rect(
                vg::Rect::from_xywh(0.0, 0.0, width as f32, height as f32),
                &bg_paint,
            );

            let tabs = vec![
                tab_bar::TabSummary {
                    title: "Backend".to_string(),
                    running: false,
                    shell_icon: tab_bar::ShellIcon::Bash,
                },
                tab_bar::TabSummary {
                    title: "PowerShell".to_string(),
                    running: false,
                    shell_icon: tab_bar::ShellIcon::PowerShell,
                },
                tab_bar::TabSummary {
                    title: "scripts".to_string(),
                    running: false,
                    shell_icon: tab_bar::ShellIcon::Zsh,
                },
                tab_bar::TabSummary {
                    title: "tools".to_string(),
                    running: false,
                    shell_icon: tab_bar::ShellIcon::Fish,
                },
            ];
            let tab_bar = tab_bar::TabBarView::new_for_render(tabs, 1);
            tab_bar.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
                scale,
            );
            save_png(&mut surface, "tab-shell-icons.png");
        }

        let bash_path = r"C:\Program Files\Git\bin\bash.exe";
        let ps_path = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
        let shells = vec![
            config::ShellConfig {
                id: 1,
                name: "bash".to_string(),
                path: bash_path.to_string(),
            },
            config::ShellConfig {
                id: 2,
                name: "PowerShell".to_string(),
                path: ps_path.to_string(),
            },
        ];

        // 2. Centered Ratatui multi-shell TUI chooser popup
        {
            let width: i32 = 960;
            let height: i32 = 560;
            let scale: f32 = 1.0;
            let tab_h = 28.0 * scale;
            let term_h = 468.0 * scale;
            let div_h = 22.0 * scale;

            let cwd = std::env::current_dir().unwrap();
            let cfg = config::Config {
                font_size: config::DEFAULT_FONT_SIZE,
                shells: shells.clone(),
                default_shell: 1,
                tabs: vec![
                    config::TabConfig {
                        cwd: cwd.to_string_lossy().into_owned(),
                        title: Some("Backend".to_string()),
                        shell_id: Some(1),
                        saved_output: None,
                    },
                    config::TabConfig {
                        cwd: cwd.to_string_lossy().into_owned(),
                        title: Some("ops".to_string()),
                        shell_id: Some(2),
                        saved_output: None,
                    },
                ],
                active_tab: 0,
            };

            let mut core = TerminalCore::new_with_config(cfg, false).unwrap();
            let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
            core.resize_to_bounds(width as f32, term_h, cell_w, cell_h);

            {
                let tab = core.active_mut();
                tab.blocks.record_start(&tab.terminal, "git status -sb", cwd.clone());
                tab.terminal.vt_write(concat!(
                    "git status -sb\r\n",
                    "\x1b[32m## main...origin/main\x1b[0m\r\n",
                    " M src/config.rs\r\n",
                    " M src/main.rs\r\n",
                    " M src/tab_bar.rs\r\n",
                ).as_bytes());
                tab.blocks.finish_active_block(0);

                tab.blocks.record_start(&tab.terminal, "ls src", cwd.clone());
                tab.terminal.vt_write(concat!(
                    "ls src\r\n",
                    "click_action.rs  config.rs        fonts.rs    pty.rs      tab_bar.rs\r\n",
                    "completion.rs    embedded_dll.rs  input_bar.rs search.rs  tests.rs\r\n",
                    "file_menu.rs     main.rs          sidebar.rs\r\n",
                ).as_bytes());
                tab.blocks.finish_active_block(0);

                let mut popup = completion::ShellPickerPopup::new(shells.clone(), 1)
                    .expect("expected shell picker popup");
                popup.move_down();
                tab.active_popup = Some(ActivePopup::ShellPicker(popup));
            }

            let mut surface = vg::surfaces::raster_n32_premul((width, height))
                .expect("create Skia raster surface");
            let canvas = surface.canvas();

            let summaries: Vec<tab_bar::TabSummary> = core
                .tabs
                .iter()
                .map(|t| tab_bar::TabSummary {
                    title: t.tab_title(),
                    running: t.command_running,
                    shell_icon: t.shell_icon,
                })
                .collect();
            let tab_bar = tab_bar::TabBarView::new_for_render(summaries, core.active_tab);
            tab_bar.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
                scale,
            );

            let term_bounds = BoundingBox::from_min_max(0.0, tab_h, width as f32, tab_h + term_h);
            core.draw_into(canvas, term_bounds, scale);

            let divider = input_bar::PromptDividerView::new_for_render(core.active().prompt_label());
            divider.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, tab_h + term_h, width as f32, tab_h + term_h + div_h),
                scale,
            );

            input_bar::TerminalInputView::draw_snapshot(
                canvas,
                BoundingBox::from_min_max(
                    0.0,
                    tab_h + term_h + div_h,
                    width as f32,
                    height as f32,
                ),
                scale,
                "",
                false,
                0.0,
            );

            save_png(&mut surface, "shell-picker.png");
        }

        // 3. PowerShell tab with classic blue (#012456) and alternating (#072E66) block theme
        {
            let width: i32 = 960;
            let height: i32 = 560;
            let scale: f32 = 1.0;
            let tab_h = 28.0 * scale;
            let term_h = 468.0 * scale;
            let div_h = 22.0 * scale;

            let cwd = std::env::current_dir().unwrap();
            let src_dir = cwd.join("src");
            let cfg = config::Config {
                font_size: config::DEFAULT_FONT_SIZE,
                shells,
                default_shell: 1,
                tabs: vec![
                    config::TabConfig {
                        cwd: cwd.to_string_lossy().into_owned(),
                        title: None,
                        shell_id: Some(1),
                        saved_output: None,
                    },
                    config::TabConfig {
                        cwd: src_dir.to_string_lossy().into_owned(),
                        title: None,
                        shell_id: Some(1),
                        saved_output: None,
                    },
                    config::TabConfig {
                        cwd: cwd.to_string_lossy().into_owned(),
                        title: Some("PowerShell".to_string()),
                        shell_id: Some(2),
                        saved_output: None,
                    },
                ],
                active_tab: 2,
            };

            let mut core = TerminalCore::new_with_config(cfg, false).unwrap();
            let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
            core.resize_to_bounds(width as f32, term_h, cell_w, cell_h);

            {
                let tab = core.active_mut();
                tab.blocks.record_start(&tab.terminal, "$PSVersionTable.PSVersion", cwd.clone());
                tab.terminal.vt_write(concat!(
                    "$PSVersionTable.PSVersion\r\n",
                    "\r\n",
                    "Major  Minor  Build  Revision\r\n",
                    "-----  -----  -----  --------\r\n",
                    "5      1      26100  7920\r\n",
                ).as_bytes());
                tab.blocks.finish_active_block(0);

                tab.blocks.record_start(
                    &tab.terminal,
                    "Get-ChildItem src | Select-Object Name, Length",
                    cwd.clone(),
                );
                tab.terminal.vt_write(concat!(
                    "Get-ChildItem src | Select-Object Name, Length\r\n",
                    "\r\n",
                    "Name             Length\r\n",
                    "----             ------\r\n",
                    "completion.rs     24812\r\n",
                    "config.rs          6904\r\n",
                    "main.rs          128440\r\n",
                    "pty.rs            15192\r\n",
                    "tab_bar.rs        34510\r\n",
                ).as_bytes());
                tab.blocks.finish_active_block(0);

                tab.blocks.record_start(&tab.terminal, "Get-Date", cwd.clone());
                tab.terminal.vt_write(concat!(
                    "Get-Date\r\n",
                    "\r\n",
                    "Wednesday, December 23, 2026 5:18:25 PM\r\n",
                ).as_bytes());
                tab.blocks.finish_active_block(0);
            }

            let mut surface = vg::surfaces::raster_n32_premul((width, height))
                .expect("create Skia raster surface");
            let canvas = surface.canvas();

            let summaries: Vec<tab_bar::TabSummary> = core
                .tabs
                .iter()
                .map(|t| tab_bar::TabSummary {
                    title: t.tab_title(),
                    running: t.command_running,
                    shell_icon: t.shell_icon,
                })
                .collect();
            let tab_bar = tab_bar::TabBarView::new_for_render(summaries, core.active_tab);
            tab_bar.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
                scale,
            );

            let term_bounds = BoundingBox::from_min_max(0.0, tab_h, width as f32, tab_h + term_h);
            core.draw_into(canvas, term_bounds, scale);

            let divider = input_bar::PromptDividerView::new_for_render(core.active().prompt_label());
            divider.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, tab_h + term_h, width as f32, tab_h + term_h + div_h),
                scale,
            );

            input_bar::TerminalInputView::draw_snapshot(
                canvas,
                BoundingBox::from_min_max(
                    0.0,
                    tab_h + term_h + div_h,
                    width as f32,
                    height as f32,
                ),
                scale,
                "",
                false,
                0.0,
            );

            save_png(&mut surface, "powershell-theme.png");
        }
    }

    #[test]
    #[ignore]
    fn generate_multi_shell_screenshots() {
        let out_dir = PathBuf::from("docs").join("screenshots");
        std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");
        render_multi_shell_screenshots(&out_dir);
    }
    #[test]
    fn terminal_selection_gesture_and_copy_text() {
        let mut core = TerminalCore::new().unwrap();
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        let bounds = BoundingBox {
            x: 0.0,
            y: 0.0,
            w: 40.0 * cell_w,
            h: 10.0 * cell_h,
        };
        core.resize_to_bounds(bounds.w, bounds.h, cell_w, cell_h);

        core.active_mut()
            .terminal
            .vt_write(b"hello worldfoo\r\nsecond line   \r\n");

        // Drag selection across "hello world"
        core.begin_selection_press(bounds, 1.0, cell_w * 0.25, cell_h * 0.5, 1);
        core.update_selection_drag(bounds, 1.0, cell_w * 10.25, cell_h * 0.5, false);
        assert_eq!(core.active().selected_text().as_deref(), Some("hello worl"));
        core.update_selection_drag(bounds, 1.0, cell_w * 10.75, cell_h * 0.5, false);
        assert!(core.finish_selection_release(bounds, 1.0, cell_w * 10.75, cell_h * 0.5).is_none());
        assert_eq!(core.active().selected_text().as_deref(), Some("hello world"));

        let sel = core.active().terminal.selection_range().expect("expected selection range");
        assert_eq!(sel.start.column.0, 0);
        assert_eq!(sel.end.column.0, 10);

        // Double-click word selection on "second"
        core.begin_selection_press(bounds, 1.0, cell_w * 2.5, cell_h * 1.5, 2);
        let _ = core.finish_selection_release(bounds, 1.0, cell_w * 2.5, cell_h * 1.5);
        assert_eq!(core.active().selected_text().as_deref(), Some("second"));

        // Triple-click line selection on row 1 (trimmed trailing spaces)
        core.begin_selection_press(bounds, 1.0, cell_w * 2.5, cell_h * 1.5, 3);
        let _ = core.finish_selection_release(bounds, 1.0, cell_w * 2.5, cell_h * 1.5);
        assert_eq!(
            core.active().selected_text().as_deref().map(str::trim_end),
            Some("second line")
        );

        core.active_mut().terminal.select_all();
        assert_eq!(core.active().selected_text().as_deref().map(str::trim_end), Some("hello worldfoo\nsecond line"));
        core.active_mut().clear_selection();
        assert!(!core.active().has_selection());
    }

    #[test]
    fn terminal_drag_across_link_cancels_pending_click_action() {
        let mut core = TerminalCore::new().unwrap();
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        let bounds = BoundingBox {
            x: 0.0,
            y: 0.0,
            w: 60.0 * cell_w,
            h: 10.0 * cell_h,
        };
        core.resize_to_bounds(bounds.w, bounds.h, cell_w, cell_h);

        core.active_mut().terminal.vt_write(b"open src/main.rs now\r\n");
        let start_x = cell_w * 6.5;
        let mid_y = cell_h * 0.5;
        let hover = core
            .resolve_hover(bounds, 1.0, start_x, mid_y)
            .expect("src/main.rs should resolve as clickable link");

        // Stationary click preserves pending action
        core.active_mut().pending_click_action = Some((start_x, mid_y, hover.action.clone()));
        core.begin_selection_press(bounds, 1.0, start_x, mid_y, 1);
        core.update_selection_drag(bounds, 1.0, start_x + 1.0, mid_y, false);
        let fired = core.finish_selection_release(bounds, 1.0, start_x + 1.0, mid_y);
        assert_eq!(fired, Some(hover.action.clone()));

        // Dragging >= 3px cancels pending action and produces text selection
        core.active_mut().pending_click_action = Some((start_x, mid_y, hover.action));
        core.begin_selection_press(bounds, 1.0, start_x, mid_y, 1);
        core.update_selection_drag(bounds, 1.0, start_x + cell_w * 6.0, mid_y, false);
        assert!(core.active().pending_click_action.is_none());
        let fired_after_drag =
            core.finish_selection_release(bounds, 1.0, start_x + cell_w * 6.0, mid_y);
        assert_eq!(fired_after_drag, None);
        assert!(core.active().selected_text().is_some());
    }

mod click_action_tests {

    use crate::click_action::*;

    #[test]
    fn extract_token_trims_delimiters_and_tracks_columns() {
        let line = "drwxr-xr-x 1 user 0 Nov 25 17:32 src  (docs),";
        let row: Vec<char> = line.chars().collect();
        let src_col = line.find("src").unwrap();
        let (s, e, tok) = extract_token_at_col(&row, src_col).unwrap();
        assert_eq!(tok, "src");
        assert_eq!(&row[s..e], &['s', 'r', 'c']);

        let docs_col = line.find("docs").unwrap() + 1;
        let (ds, de, dtok) = extract_token_at_col(&row, docs_col).unwrap();
        assert_eq!(dtok, "docs");
        assert_eq!(&row[ds..de], &['d', 'o', 'c', 's']);

        // Clicking on whitespace returns None.
        assert!(extract_token_at_col(&row, src_col - 1).is_none());
    }

    #[test]
    fn router_resolves_directories_and_ignores_files_and_dot() {
        let cwd = std::env::current_dir().unwrap();
        let router = ClickRouter::with_defaults();

        // Directory in ls -la output -> cd src
        let row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 src".chars().collect();
        let col = row.len() - 1;
        let resolved = router
            .resolve_at_col(&row, col, &cwd, &cwd)
            .expect("src should be clickable");
        assert_eq!(resolved.action, ClickAction::RunCommand("cd src".to_owned()));
        assert_eq!(resolved.start_col, (row.len() - 3) as u16);
        assert_eq!(resolved.end_col, row.len() as u16);

        // Parent directory '..' -> cd ..
        let parent_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 ..".chars().collect();
        let parent_res = router
            .resolve_at_col(&parent_row, parent_row.len() - 1, &cwd, &cwd)
            .expect(".. should be clickable");
        assert_eq!(
            parent_res.action,
            ClickAction::RunCommand("cd ..".to_owned())
        );

        // Bare '.' is ignored.
        let dot_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 .".chars().collect();
        assert!(router.resolve_at_col(&dot_row, dot_row.len() - 1, &cwd, &cwd).is_none());

        // Text file -> OpenSidebar (Text).
        let file_row: Vec<char> = "-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml".chars().collect();
        let file_res = router
            .resolve_at_col(&file_row, file_row.len() - 1, &cwd, &cwd)
            .expect("Cargo.toml should be clickable as a text file");
        assert_eq!(
            file_res.action,
            ClickAction::OpenSidebar {
                path: cwd.join("Cargo.toml"),
                kind: SidebarKind::Text,
            }
        );

        // PNG image -> OpenSidebar (Image).
        let png_path = cwd.join("docs/screenshots/overview-blocks.png");
        if png_path.is_file() {
            let png_row: Vec<char> = "docs/screenshots/overview-blocks.png".chars().collect();
            let png_res = router
                .resolve_at_col(&png_row, 5, &cwd, &cwd)
                .expect("PNG image should be clickable");
            assert_eq!(
                png_res.action,
                ClickAction::OpenSidebar {
                    path: png_path,
                    kind: SidebarKind::Image,
                }
            );
        }
    }

    #[test]
    fn shell_quote_handles_spaces_and_quotes() {
        assert_eq!(shell_quote("src/sub_dir"), "src/sub_dir");
        assert_eq!(shell_quote("my folder"), "'my folder'");
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }

    #[test]
    fn resolve_file_at_col_handles_text_image_binary_and_skips_dirs() {
        let cwd = std::env::current_dir().unwrap();

        // Text file -> SidebarKind::Text
        let text_row: Vec<char> = "-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml".chars().collect();
        let text_res = resolve_file_at_col(&text_row, text_row.len() - 1, &cwd)
            .expect("Cargo.toml should resolve as a file");
        assert_eq!(text_res.path, cwd.join("Cargo.toml"));
        assert_eq!(text_res.sidebar_kind, Some(SidebarKind::Text));

        // Image file -> SidebarKind::Image
        let png_path = cwd.join("docs/screenshots/overview-blocks.png");
        if png_path.is_file() {
            let png_row: Vec<char> = "docs/screenshots/overview-blocks.png".chars().collect();
            let png_res = resolve_file_at_col(&png_row, 5, &cwd)
                .expect("PNG image should resolve as a file");
            assert_eq!(png_res.path, png_path);
            assert_eq!(png_res.sidebar_kind, Some(SidebarKind::Image));
        }

        // Binary file (NUL bytes) -> sidebar_kind is None, still resolves as a file
        let bin_path = std::env::temp_dir().join("newterm_test_binary_file.bin");
        std::fs::write(&bin_path, b"\x00\x01\x02\x03BIN").unwrap();
        let bin_str = bin_path.to_string_lossy().into_owned();
        let bin_row: Vec<char> = bin_str.chars().collect();
        let bin_res = resolve_file_at_col(&bin_row, 0, &cwd)
            .expect("binary file should resolve for right-click menu");
        assert_eq!(bin_res.path, bin_path);
        assert_eq!(bin_res.sidebar_kind, None);
        let _ = std::fs::remove_file(&bin_path);

        // Directories and '.' are ignored.
        let dir_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 src".chars().collect();
        assert!(resolve_file_at_col(&dir_row, dir_row.len() - 1, &cwd).is_none());
        let dot_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 .".chars().collect();
        assert!(resolve_file_at_col(&dot_row, dot_row.len() - 1, &cwd).is_none());
    }

    #[test]
    fn extract_url_handles_schemes_punctuation_and_embedded_links() {
        let cases = [
            (
                "see https://example.com/docs.",
                "https://example.com/docs",
            ),
            (
                "api http://localhost:8080/path?a=1&b=2#top,",
                "http://localhost:8080/path?a=1&b=2#top",
            ),
            ("ipv6 http://[::1]:8080;", "http://[::1]:8080"),
            (
                "check 'https://crates.io/crates/NewTerm'!",
                "https://crates.io/crates/NewTerm",
            ),
            (
                "wiki (https://en.wikipedia.org/wiki/Rust_(programming_language))?",
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            ),
            ("[docs](https://example.com/a)", "https://example.com/a"),
            ("url=https://example.com/b", "https://example.com/b"),
        ];

        for (line, expected) in cases {
            let row: Vec<char> = line.chars().collect();
            let start_col = line.find(expected).unwrap();
            let end_col = start_col + expected.len();
            let (s, e, url) = extract_url_at_col(&row, start_col + 2)
                .unwrap_or_else(|| panic!("expected URL in {line:?}"));
            assert_eq!(url, expected, "line={line:?}");
            assert_eq!((s, e), (start_col, end_col), "line={line:?}");
        }

        // Bare scheme with empty host is rejected.
        let bare: Vec<char> = "broken https:// here".chars().collect();
        assert!(extract_url_at_col(&bare, 9).is_none());
    }

    #[test]
    fn router_resolves_urls_to_open_url() {
        let cwd = std::env::current_dir().unwrap();
        let router = ClickRouter::with_defaults();
        let line = "Docs: https://github.com/cbeust/new-term!";
        let row: Vec<char> = line.chars().collect();
        let start = line.find("https://").unwrap();
        let end = line.len() - 1;

        let resolved = router
            .resolve_at_col(&row, start + 5, &cwd, &cwd)
            .expect("URL should resolve via ClickRouter");
        assert_eq!(resolved.start_col, start as u16);
        assert_eq!(resolved.end_col, end as u16);
        assert_eq!(
            resolved.target,
            ClickTarget::Url("https://github.com/cbeust/new-term".to_owned())
        );
        assert_eq!(
            resolved.action,
            ClickAction::OpenUrl("https://github.com/cbeust/new-term".to_owned())
        );
    }
}

mod completion_tests {

    use crate::completion::*;

    #[test]
    fn find_token_handles_command_and_argument_positions() {
        assert_eq!(find_completion_token("ca", 2), (0, 2, true));
        assert_eq!(find_completion_token("ls src/", 7), (3, 7, false));
        assert_eq!(find_completion_token("ls ", 3), (3, 3, false));
        assert_eq!(find_completion_token("echo hi | gr", 12), (10, 12, true));
        assert_eq!(find_completion_token("ls \"my fi", 9), (3, 9, false));
    }

    #[test]
    fn popup_navigation_selection_and_ratatui_render() {
        let cwd = std::env::current_dir().unwrap();
        let action = CompletionPopup::open("ls src/", 7, &cwd);
        let CompletionAction::ShowPopup(mut popup) = action else {
            panic!("expected multiple completions for 'ls src/'");
        };

        assert!(popup.items().len() >= 4);
        assert_eq!(popup.selected_index(), 0);

        // Move down, then wrap up.
        popup.move_down();
        assert_eq!(popup.selected_index(), 1);
        popup.move_up();
        assert_eq!(popup.selected_index(), 0);
        popup.move_up();
        assert_eq!(popup.selected_index(), popup.items().len() - 1);
        popup.move_down();
        assert_eq!(popup.selected_index(), 0);

        // Render text-mode Ratatui box and verify borders + items appear.
        let buf = popup
            .render_buffer(80, 20)
            .expect("should render Ratatui buffer");
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(rendered.contains("Completions (1/"), "missing title:\n{rendered}");
        assert!(rendered.contains("╭"), "missing rounded border:\n{rendered}");
        assert!(rendered.contains("> "), "missing highlight symbol:\n{rendered}");
        assert!(rendered.contains("main.rs"), "missing src/main.rs:\n{rendered}");

        // Applying selection replaces only the completed token.
        let (completed, cursor_chars) = popup.apply_selection().expect("selection should apply");
        assert!(completed.starts_with("ls src/"));
        assert!(completed.ends_with(' '));
        assert_eq!(cursor_chars, completed.chars().count());
    }

    #[test]
    fn unique_completion_returns_immediate() {
        let cwd = std::env::current_dir().unwrap();
        let action = CompletionPopup::open("cat Cargo.t", 11, &cwd);
        match action {
            CompletionAction::Immediate { text, cursor_chars } => {
                assert_eq!(text, "cat Cargo.toml ");
                assert_eq!(cursor_chars, text.chars().count());
            }
            other => panic!("expected Immediate completion, got {other:?}"),
        }
    }

    #[test]
    fn history_popup_navigation_and_ratatui_render() {
        assert!(HistoryPopup::new(Vec::new()).is_none());

        let mut popup = HistoryPopup::new(vec![
            HistoryEntry {
                command: "cargo test".to_owned(),
                start_y: 25,
            },
            HistoryEntry {
                command: "git status".to_owned(),
                start_y: 10,
            },
            HistoryEntry {
                command: "ls -la".to_owned(),
                start_y: 0,
            },
        ])
        .expect("non-empty history should open popup");

        assert_eq!(popup.selected_entry().unwrap().command, "cargo test");
        assert_eq!(popup.selected_entry().unwrap().start_y, 25);

        popup.move_down();
        assert_eq!(popup.selected_entry().unwrap().command, "git status");
        assert_eq!(popup.selected_entry().unwrap().start_y, 10);

        popup.move_down();
        assert_eq!(popup.selected_entry().unwrap().command, "ls -la");
        assert_eq!(popup.selected_entry().unwrap().start_y, 0);

        // Wrap back to newest.
        popup.move_down();
        assert_eq!(popup.selected_entry().unwrap().command, "cargo test");

        // Wrap up to oldest.
        popup.move_up();
        assert_eq!(popup.selected_entry().unwrap().command, "ls -la");

        let buf = popup
            .render_buffer(80, 20)
            .expect("should render history popup");
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(rendered.contains("History (3/3)"), "missing title:\n{rendered}");
        assert!(rendered.contains("cargo test"), "missing command:\n{rendered}");
        assert!(rendered.contains("> ls -la"), "missing highlighted item:\n{rendered}");
    }

    #[test]
    fn shell_picker_requires_multiple_shells() {
        use crate::config::ShellConfig;

        assert!(ShellPickerPopup::new(vec![], 1).is_none());

        let one = vec![ShellConfig {
            id: 1,
            name: "bash".to_string(),
            path: "/bin/bash".to_string(),
        }];
        assert!(ShellPickerPopup::new(one, 1).is_none());

        let one_blank = vec![
            ShellConfig {
                id: 1,
                name: "bash".to_string(),
                path: "/bin/bash".to_string(),
            },
            ShellConfig {
                id: 2,
                name: "empty".to_string(),
                path: "   ".to_string(),
            },
        ];
        assert!(ShellPickerPopup::new(one_blank, 1).is_none());
    }

    #[test]
    fn shell_picker_selects_default_navigates_and_renders_tui() {
        use crate::config::ShellConfig;

        let shells = vec![
            ShellConfig {
                id: 1,
                name: "bash".to_string(),
                path: r"C:\Program Files\Git\bin\bash.exe".to_string(),
            },
            ShellConfig {
                id: 2,
                name: "PowerShell".to_string(),
                path: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".to_string(),
            },
        ];
        let mut popup = ShellPickerPopup::new(shells, 2).expect("expected shell picker popup");

        assert_eq!(popup.selected_shell().unwrap().id, 2);

        popup.move_down();
        assert_eq!(popup.selected_shell().unwrap().id, 1);

        popup.move_up();
        assert_eq!(popup.selected_shell().unwrap().id, 2);

        let buf = popup
            .render_buffer(80, 24)
            .expect("should render shell picker popup");
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(rendered.contains("New Tab"), "missing title:\n{rendered}");
        assert!(rendered.contains("bash"), "missing bash entry:\n{rendered}");
        assert!(
            rendered.contains("PowerShell"),
            "missing PowerShell entry:\n{rendered}"
        );
        assert!(
            rendered.contains("(default)"),
            "missing default marker:\n{rendered}"
        );
        assert!(
            rendered.contains("> "),
            "missing highlight symbol:\n{rendered}"
        );
    }
}

mod config_tests {
    use std::path::PathBuf;

    use crate::config::*;

    #[test]
    fn config_roundtrip_and_clamping() {
        let dir = std::env::temp_dir().join(format!("newterm-config-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let _ = std::fs::remove_dir_all(&dir);

        // Missing file falls back to default.
        assert_eq!(Config::load_from(&path), Config::default());

        // Save and reload custom font size and tabs (including custom tab titles).
        let src_dir = std::env::current_dir().unwrap().join("src");
        let cfg = Config {
            font_size: 19.0,
            shells: default_shells(),
            default_shell: DEFAULT_BASH_SHELL_ID,
            tabs: vec![
                TabConfig {
                    cwd: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    title: None,
                    shell_id: None,
                    saved_output: None,
                },
                TabConfig {
                    cwd: src_dir.to_string_lossy().into_owned(),
                    title: Some("Backend".to_owned()),
                    shell_id: None,
                    saved_output: None,
                },
            ],
            active_tab: 1,
        };
        cfg.save_to(&path).expect("save config.json");
        let loaded = Config::load_from(&path);
        assert_eq!(loaded, cfg);

        let fallback = std::env::current_dir().unwrap();
        let (tabs, active) = loaded.resolved_tabs(&fallback);
        assert_eq!(
            tabs,
            vec![
                ResolvedTabConfig {
                    cwd: fallback.clone(),
                    title: None,
                    shell_id: None,
                    saved_output: None,
                },
                ResolvedTabConfig {
                    cwd: src_dir,
                    title: Some("Backend".to_owned()),
                    shell_id: None,
                    saved_output: None,
                },
            ]
        );
        assert_eq!(active, 1);

        // Missing directory in saved tab falls back cleanly and clamps active_tab.
        let stale = Config {
            font_size: 15.0,
            shells: default_shells(),
            default_shell: DEFAULT_BASH_SHELL_ID,
            tabs: vec![TabConfig {
                cwd: "/nonexistent/path/for/newterm/test".to_owned(),
                title: Some("   ".to_owned()),
                shell_id: None,
                saved_output: None,
            }],
            active_tab: 5,
        };
        let (stale_tabs, stale_active) = stale.resolved_tabs(&fallback);
        assert_eq!(
            stale_tabs,
            vec![ResolvedTabConfig {
                cwd: fallback,
                title: None,
                shell_id: None,
                saved_output: None,
            }]
        );
        assert_eq!(stale_active, 0);

        // Out-of-range values in JSON are clamped on load.
        std::fs::write(&path, r#"{"font_size": 200.0}"#).unwrap();
        assert_eq!(Config::load_from(&path).font_size, MAX_FONT_SIZE);

        std::fs::write(&path, r#"{"font_size": 2.0}"#).unwrap();
        assert_eq!(Config::load_from(&path).font_size, MIN_FONT_SIZE);

        // Invalid JSON falls back to default.
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Config::load_from(&path), Config::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_config_includes_bash_default_and_powershell() {
        let mut cfg = Config::default();
        assert_eq!(cfg.default_shell, DEFAULT_BASH_SHELL_ID);
        assert_eq!(cfg.shells[0].id, DEFAULT_BASH_SHELL_ID);
        assert_eq!(cfg.shells[0].name, "bash");
        assert!(!cfg.shells[0].path.is_empty());

        #[cfg(windows)]
        {
            assert!(cfg.shells.len() >= 2);
            assert_eq!(cfg.shells[1].id, DEFAULT_POWERSHELL_SHELL_ID);
            assert_eq!(cfg.shells[1].name, "PowerShell");
            let ps_path = PathBuf::from(&cfg.shells[1].path);
            assert!(
                ps_path.is_file(),
                "expected PowerShell executable to exist at {}",
                ps_path.display()
            );

            cfg.default_shell = DEFAULT_POWERSHELL_SHELL_ID;
            assert_eq!(cfg.default_shell_path().as_deref(), Some(ps_path.as_path()));
        }

        // Legacy JSON without shell fields loads defaults with bash as default.
        let legacy: Config = serde_json::from_str(r#"{"font_size": 14.0}"#).unwrap();
        assert_eq!(legacy.default_shell, DEFAULT_BASH_SHELL_ID);
        assert_eq!(legacy.shells, default_shells());

        // Accept `"Default shell"` alias when loading JSON.
        let aliased: Config = serde_json::from_str(
            r#"{"shells":[{"id":1,"name":"bash","path":"bash"},{"id":2,"name":"PowerShell","path":"pwsh"}],"Default shell":2}"#,
        )
        .unwrap();
        assert_eq!(aliased.default_shell, DEFAULT_POWERSHELL_SHELL_ID);
        assert_eq!(
            aliased.default_shell_path(),
            Some(PathBuf::from("pwsh"))
        );
    }
}

#[cfg(all(windows, target_env = "msvc"))]
mod file_menu_tests {
    use std::path::{Path, PathBuf};
    use vizia::prelude::BoundingBox;
    use vizia::vg;
    use crate::click_action::SidebarKind;
    use crate::fonts::UiFont;

    use crate::file_menu::*;

    #[test]
    fn clean_native_path_resolves_dot_segments_without_verbatim_prefix() {
        let cwd = std::env::current_dir().unwrap();
        let cleaned = clean_native_path(Path::new("./src/../Cargo.toml"));
        assert_eq!(cleaned, cwd.join("Cargo.toml"));
        let s = cleaned.to_string_lossy();
        assert!(
            !s.starts_with(r"\\?\"),
            "clean_native_path should not introduce verbatim prefix: {s}"
        );
    }

    #[test]
    fn menu_layout_clamps_to_bounds_and_hits_all_items() {
        let ui_font = UiFont::load();
        let bounds = BoundingBox::from_min_max(0.0, 28.0, 400.0, 300.0);
        // Anchor near bottom-right corner to exercise clamping.
        let menu = FileContextMenu::new(
            PathBuf::from("Cargo.toml"),
            Some(SidebarKind::Text),
            (2, 10, 20),
            390.0,
            260.0,
        );
        let (font, _, _) = ui_font.font_for_size(13.0);
        let layout = menu.compute_layout(bounds, 1.0, &font);

        assert!(layout.rect.left >= bounds.x + 4.0 - 0.01);
        assert!(layout.rect.right <= bounds.x + bounds.w - 4.0 + 0.01);
        assert!(layout.rect.top >= bounds.y + 4.0 - 0.01);
        assert!(layout.rect.bottom <= bounds.y + bounds.h - 4.0 + 0.01);

        let mid_x = layout.rect.left + layout.rect.width() * 0.5;
        for idx in 0..FileMenuItem::ALL.len() {
            let row_mid_y = layout.rect.top + layout.pad_y + (idx as f32 + 0.5) * layout.row_h;
            assert_eq!(
                menu.item_at(bounds, 1.0, &ui_font, mid_x, row_mid_y),
                Some(idx)
            );
            assert!(menu.contains_point(bounds, 1.0, &ui_font, mid_x, row_mid_y));
        }

        // Outside menu bounds returns None / false.
        assert_eq!(
            menu.item_at(bounds, 1.0, &ui_font, layout.rect.left - 10.0, layout.rect.top),
            None
        );
        assert!(!menu.contains_point(bounds, 1.0, &ui_font, layout.rect.left - 10.0, layout.rect.top));
    }

    #[test]
    fn menu_keyboard_navigation_wraps() {
        let mut menu = FileContextMenu::new(
            PathBuf::from("Cargo.toml"),
            Some(SidebarKind::Text),
            (0, 0, 10),
            20.0,
            20.0,
        );
        assert_eq!(menu.hovered, None);

        menu.move_down();
        assert_eq!(menu.hovered, Some(0));
        menu.move_down();
        assert_eq!(menu.hovered, Some(1));
        menu.move_down();
        assert_eq!(menu.hovered, Some(2));
        menu.move_down();
        assert_eq!(menu.hovered, Some(3));
        menu.move_down();
        assert_eq!(menu.hovered, Some(0));

        menu.move_up();
        assert_eq!(menu.hovered, Some(3));
        menu.move_up();
        assert_eq!(menu.hovered, Some(2));
    }

    #[test]
    fn menu_draws_onto_raster_surface_with_and_without_hover() {
        let ui_font = UiFont::load();
        let bounds = BoundingBox::from_min_max(0.0, 0.0, 600.0, 400.0);
        let mut surface =
            vg::surfaces::raster_n32_premul((600, 400)).expect("create Skia raster surface");
        let mut menu = FileContextMenu::new(
            PathBuf::from("Cargo.toml"),
            Some(SidebarKind::Text),
            (1, 5, 15),
            40.0,
            40.0,
        );

        menu.draw(surface.canvas(), bounds, 1.0, &ui_font);
        menu.hovered = Some(2);
        menu.draw(surface.canvas(), bounds, 1.0, &ui_font);
    }
}

mod input_bar_tests {
    use crate::fonts::MonoFonts;

    use crate::input_bar::{
        InputBuffer, byte_index_at_x, format_prompt_from_pwd, shorten_home_path,
        spinner_dot_alpha,
    };

    #[test]
    fn input_buffer_editing_and_utf8() {
        let mut buf = InputBuffer::new();
        buf.insert_char('l');
        buf.insert_char('s');
        buf.insert_char(' ');
        buf.insert_char('é');
        assert_eq!(buf.text(), "ls é");

        buf.move_left();
        buf.insert_char('-');
        assert_eq!(buf.text(), "ls -é");

        buf.backspace();
        assert_eq!(buf.text(), "ls é");

        buf.move_home();
        buf.delete();
        assert_eq!(buf.text(), "s é");

        buf.move_end();
        buf.delete_prev_word();
        assert_eq!(buf.text(), "s ");
    }

    #[test]
    fn input_buffer_history_and_draft_preservation() {
        let mut buf = InputBuffer::new();
        buf.insert_str("echo one");
        assert_eq!(buf.submit(), "echo one");
        buf.insert_str("pwd");
        assert_eq!(buf.submit(), "pwd");
        assert!(buf.is_empty());

        buf.insert_str("draft");
        buf.history_prev();
        assert_eq!(buf.text(), "pwd");
        buf.history_prev();
        assert_eq!(buf.text(), "echo one");
        buf.history_next();
        assert_eq!(buf.text(), "pwd");
        buf.history_next();
        assert_eq!(buf.text(), "draft");
    }

    #[test]
    fn input_buffer_line_clear_shortcuts() {
        let mut buf = InputBuffer::new();
        buf.insert_str("alpha\nbeta\rgamma");
        assert_eq!(buf.text(), "alpha beta gamma");

        buf.move_home();
        for _ in 0..6 {
            buf.move_right();
        }
        buf.clear_before_cursor();
        assert_eq!(buf.text(), "beta gamma");

        for _ in 0..4 {
            buf.move_right();
        }
        buf.clear_after_cursor();
        assert_eq!(buf.text(), "beta");
    }

    #[test]
    fn prompt_formatting_and_osc7_decoding() {
        assert_eq!(
            shorten_home_path("/c/Users/cedri/rust/tty", Some(r"C:\Users\cedri")),
            "~/rust/tty"
        );
        assert_eq!(
            shorten_home_path("/home/alice/work", Some("/home/alice")),
            "~/work"
        );
        assert_eq!(
            format_prompt_from_pwd("file://Zenbook2/c/Program%20Files/Git").as_deref(),
            Some("C:/Program Files/Git")
        );
    }

    #[test]
    fn input_buffer_sync_completed_line() {
        let mut buf = InputBuffer::new();
        buf.set_text_and_cursor_chars("ls Cargo.toml ".to_owned(), 14);
        assert_eq!(buf.text(), "ls Cargo.toml ");
        assert_eq!(buf.cursor(), "ls Cargo.toml ".len());

        buf.set_text_and_cursor_chars("echo café".to_owned(), 7);
        assert_eq!(buf.cursor(), "echo ca".len());

        buf.set_text_and_cursor_chars("abc".to_owned(), 99);
        assert_eq!(buf.cursor(), 3);
    }

    #[test]
    fn spinner_dot_alpha_advances_and_bounds() {
        let dots_t0: Vec<u8> = (0..8).map(|i| spinner_dot_alpha(i, 8, 0.0)).collect();
        let dots_t1: Vec<u8> = (0..8).map(|i| spinner_dot_alpha(i, 8, 0.2)).collect();
        assert_ne!(dots_t0, dots_t1);
        assert_eq!(dots_t0[0], 255);
        for alpha in dots_t0.into_iter().chain(dots_t1) {
            assert!((45..=255).contains(&alpha));
        }
    }

    #[test]
    fn input_buffer_selection_copy_cut_and_replace() {
        let mut buf = InputBuffer::new();
        buf.insert_str("cargo test --release");
        assert_eq!(buf.selected_text(), None);

        // Shift+Left selects "release" (7 chars)
        for _ in 0..7 {
            buf.select_left();
        }
        assert_eq!(buf.selected_text(), Some("release"));

        // Cut selection
        assert_eq!(buf.cut_selection().as_deref(), Some("release"));
        assert_eq!(buf.text(), "cargo test --");
        assert_eq!(buf.selected_text(), None);

        // Typing replaces selection
        buf.move_home();
        buf.move_word_right(true);
        assert_eq!(buf.selected_text(), Some("cargo"));
        buf.insert_char('x');
        assert_eq!(buf.text(), "x test --");
        assert_eq!(buf.selected_text(), None);

        // Select word at position
        buf.select_word_at(3);
        assert_eq!(buf.selected_text(), Some("test"));

        // Left/Right collapses active selection to its edges
        buf.move_left();
        assert_eq!(buf.selected_text(), None);
        assert_eq!(buf.cursor(), 2);

        buf.select_word_at(3);
        buf.move_right();
        assert_eq!(buf.selected_text(), None);
        assert_eq!(buf.cursor(), 6);

        // Select home / end + delete/backspace
        buf.select_end();
        assert_eq!(buf.selected_text(), Some(" --"));
        buf.backspace();
        assert_eq!(buf.text(), "x test");

        buf.select_home();
        assert_eq!(buf.selected_text(), Some("x test"));
        buf.delete();
        assert_eq!(buf.text(), "");

        // Select all & clear
        buf.insert_str("git status");
        buf.select_all();
        assert_eq!(buf.selected_text(), Some("git status"));
        buf.move_word_left(false);
        assert_eq!(buf.selected_text(), None);
        assert_eq!(buf.cursor(), 4);
    }

    #[test]
    fn byte_index_at_x_maps_click_positions() {
        let fonts = MonoFonts::load();
        let (font, _, _, _, _, _, _) = fonts.fonts_for_size(15.0);
        let text = "echo café ok";
        assert_eq!(byte_index_at_x(text, &font, -10.0), 0);
        assert_eq!(byte_index_at_x(text, &font, 0.0), 0);
        let mid_w = font.measure_str("echo ca", None).0;
        let mid_idx = byte_index_at_x(text, &font, mid_w);
        assert!(text.is_char_boundary(mid_idx));
        assert_eq!(&text[..mid_idx], "echo ca");
        let far_idx = byte_index_at_x(text, &font, 10_000.0);
        assert_eq!(far_idx, text.len());
    }
}

mod pty_tests {
    use std::time::Duration;

    use crate::pty::*;

    #[cfg(windows)]
    fn read_with_retry(
        mut read: impl FnMut() -> std::io::Result<Vec<u8>>,
    ) -> std::io::Result<Vec<u8>> {
        for _ in 0..1000 {
            match read() {
                // A file being replaced can briefly be inaccessible on Windows.
                Err(err) if err.raw_os_error() == Some(5) => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                result => return result,
            }
        }
        read()
    }

    #[cfg(windows)]
    #[test]
    fn rcfile_read_retries_only_access_denied() {
        let mut attempts = 0;
        let result = read_with_retry(|| {
            attempts += 1;
            if attempts == 1 {
                Err(std::io::Error::from_raw_os_error(5))
            } else {
                Ok(b"complete".to_vec())
            }
        });
        assert_eq!(result.unwrap(), b"complete");
        assert_eq!(attempts, 2);

        let mut attempts = 0;
        let result = read_with_retry(|| {
            attempts += 1;
            Err(std::io::Error::from_raw_os_error(2))
        });
        assert_eq!(result.unwrap_err().raw_os_error(), Some(2));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn concurrent_rcfile_writes_never_expose_partial_contents() {
        let dir = std::env::temp_dir().join(format!("newterm-rcfile-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("bashrc");
        let contents = vec![b'x'; 8192];
        std::fs::write(&path, &contents).unwrap();

        std::thread::scope(|scope| {
            for _ in 0..8 {
                let path = &path;
                let contents = &contents;
                scope.spawn(move || {
                    for _ in 0..100 {
                        write_rcfile_atomically(path, contents).unwrap();
                        #[cfg(windows)]
                        let read = read_with_retry(|| std::fs::read(path)).unwrap();
                        #[cfg(not(windows))]
                        let read = std::fs::read(path).unwrap();
                        assert_eq!(read, *contents);
                    }
                });
            }
        });

        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn powershell_pty_spawns_and_runs_command() {
        let ps = find_powershell().expect("PowerShell should be found on Windows");
        let pty = PtySession::spawn_with_shell(80, 24, 9, 18, None, Some(&ps), || {})
            .expect("spawn PowerShell PTY");
        let mut out = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut sent = false;

        while std::time::Instant::now() < deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    out.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
            if !sent && (out.contains("133;A") || out.contains("\x1b[6n")) {
                if out.contains("\x1b[6n") {
                    pty.write_all(b"\x1b[1;1R");
                }
                if out.contains("133;A") {
                    pty.write_all(b"echo PS_SHELL_OK_42\r");
                    sent = true;
                }
            }
            if sent && out.contains("PS_SHELL_OK_42") {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        if !sent {
            pty.write_all(b"echo PS_SHELL_OK_42\r");
            let fallback_deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < fallback_deadline {
                while let Ok(ev) = pty.try_recv() {
                    if let PtyEvent::Output(bytes) = ev {
                        out.push_str(&String::from_utf8_lossy(&bytes));
                    }
                }
                if out.contains("PS_SHELL_OK_42") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }

        pty.write_all(b"exit\r");
        assert!(
            out.contains("PS_SHELL_OK_42"),
            "expected PowerShell output to contain PS_SHELL_OK_42, got: {out:?}"
        );
    }
}

mod search_tests {
    use crate::vt::VtTerminal;
    use crate::search::*;

    #[test]
    fn search_finds_case_insensitive_matches_and_cycles() {
        let mut terminal = VtTerminal::new(40, 5, 100);
        terminal.vt_write(b"Hello world\r\nfoo bar hello\r\nHELLO again\r\n");

        let mut search = SearchState::default();
        assert!(!search.is_open());

        search.open(&terminal);
        assert!(search.is_open());

        let y = search.push_str("hello", &terminal).expect("should match");
        assert_eq!(search.matches().len(), 3);
        assert_eq!(search.current_index(), 2);
        assert_eq!(y, 2);

        // Next wraps to match 0.
        assert_eq!(search.next_match(), Some(0));
        assert_eq!(search.current_index(), 0);

        // Prev wraps back to match 2.
        assert_eq!(search.prev_match(), Some(2));
        assert_eq!(search.current_index(), 2);

        // Backspace narrows query to "hell" -> still 3 matches.
        search.backspace(&terminal);
        assert_eq!(search.matches().len(), 3);

        search.close();
        assert!(!search.is_open());
        assert!(search.matches().is_empty());
    }
}

mod sidebar_tests {

    use crate::sidebar::*;

    #[test]
    fn read_text_preview_highlights_rust_and_toml() {
        let rs_path = std::env::current_dir().unwrap().join("src/fonts.rs");
        let (lines, syntax_name, truncated) = read_text_preview(&rs_path);
        assert!(!truncated);
        assert_eq!(syntax_name, "Rust");
        // Verify syntax highlighting produces multiple distinct colors across spans.
        let distinct_colors: std::collections::HashSet<(u8, u8, u8)> = lines
            .iter()
            .flat_map(|l| l.iter().map(|s| (s.color.r(), s.color.g(), s.color.b())))
            .collect();
        assert!(
            distinct_colors.len() >= 3,
            "expected multiple highlight colors for Rust file, got {}",
            distinct_colors.len()
        );
        let full_text: String = lines
            .iter()
            .flat_map(|l| l.iter().map(|s| s.text.as_str()))
            .collect();
        assert!(full_text.contains("struct MonoFonts"));
    }

    #[test]
    fn load_image_preview_decodes_screenshot_png() {
        let path = std::env::current_dir()
            .unwrap()
            .join("docs/screenshots/overview-blocks.png");
        if path.is_file() {
            let (_img, w, h) = load_image_preview(&path).expect("should decode PNG");
            assert_eq!(w, 920);
            assert_eq!(h, 560);
        }
    }

    #[test]
    fn clamp_sidebar_width_respects_min_and_max_bounds() {
        assert_eq!(clamp_sidebar_width(50.0, 920.0), MIN_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(400.0, 920.0), 400.0);
        assert_eq!(
            clamp_sidebar_width(900.0, 920.0),
            920.0 - MIN_TERMINAL_WIDTH
        );
    }
}

mod tab_bar_tests {
    use vizia::prelude::BoundingBox;
    use crate::fonts::UiFont;

    use crate::tab_bar::*;

    #[test]
    fn rename_state_editing_and_normalization() {
        let mut state = TabRenameState::new(1, "proj".to_string());
        assert_eq!(state.cursor, 4);

        state.insert_str("ect\n");
        assert_eq!(state.text, "project");
        assert_eq!(state.normalized_name(), Some("project".to_string()));

        state.move_left();
        state.backspace();
        assert_eq!(state.text, "projet");

        state.move_home();
        state.delete();
        assert_eq!(state.text, "rojet");

        state.clear();
        state.insert_str("   ");
        assert_eq!(state.normalized_name(), None);
    }

    #[test]
    fn tab_context_menu_hit_testing_and_clamping() {
        let ui_font = UiFont::load();
        let bounds = BoundingBox::from_min_max(0.0, 28.0, 800.0, 600.0);
        let menu = TabContextMenu::new(0, 40.0);

        // Inside the "Rename" row near top-left of terminal area.
        assert!(menu.contains_point(bounds, 1.0, &ui_font, 60.0, 45.0));
        assert!(menu.is_rename_at(bounds, 1.0, &ui_font, 60.0, 45.0));

        // Far outside the menu.
        assert!(!menu.contains_point(bounds, 1.0, &ui_font, 500.0, 300.0));
        assert!(!menu.is_rename_at(bounds, 1.0, &ui_font, 500.0, 300.0));

        // Anchor near right edge should clamp inside bounds.
        let right_menu = TabContextMenu::new(2, 795.0);
        assert!(right_menu.contains_point(bounds, 1.0, &ui_font, 750.0, 45.0));
    }

    #[test]
    fn shell_icon_detection_for_bash_powershell_and_others() {
        use std::path::Path;

        assert_eq!(
            ShellIcon::from_shell(Some("bash"), Some(Path::new(r"C:\Program Files\Git\bin\bash.exe"))),
            ShellIcon::Bash
        );
        assert_eq!(
            ShellIcon::from_shell(None, Some(Path::new("/usr/bin/bash"))),
            ShellIcon::Bash
        );
        assert_eq!(
            ShellIcon::from_shell(
                Some("PowerShell"),
                Some(Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"))
            ),
            ShellIcon::PowerShell
        );
        assert_eq!(
            ShellIcon::from_shell(None, Some(Path::new("/usr/local/bin/pwsh"))),
            ShellIcon::PowerShell
        );
        assert_eq!(
            ShellIcon::from_shell(Some("Command Prompt"), Some(Path::new(r"C:\Windows\System32\cmd.exe"))),
            ShellIcon::Cmd
        );
        assert_eq!(
            ShellIcon::from_shell(Some("zsh"), Some(Path::new("/bin/zsh"))),
            ShellIcon::Zsh
        );
        assert_eq!(
            ShellIcon::from_shell(Some("fish"), Some(Path::new("/usr/bin/fish"))),
            ShellIcon::Fish
        );
        assert_eq!(
            ShellIcon::from_shell(Some("nushell"), Some(Path::new("/usr/bin/nu"))),
            ShellIcon::Generic
        );
        assert_eq!(ShellIcon::from_shell(None, None), ShellIcon::Bash);
    }

    #[test]
    fn tab_bar_draws_shell_icons_onto_raster_surface() {
        use vizia::vg;

        let tabs = vec![
            TabSummary {
                title: "bash-tab".to_string(),
                running: false,
                shell_icon: ShellIcon::Bash,
            },
            TabSummary {
                title: "ps-tab".to_string(),
                running: false,
                shell_icon: ShellIcon::PowerShell,
            },
        ];
        let tab_bar = TabBarView::new_for_render(tabs, 0);
        let width = 500;
        let height = 28;
        let mut surface = vg::surfaces::raster_n32_premul((width, height))
            .expect("create Skia raster surface");
        let canvas = surface.canvas();
        tab_bar.draw_into(
            canvas,
            BoundingBox::from_min_max(0.0, 0.0, width as f32, height as f32),
            1.0,
        );

        let image = surface.image_snapshot();
        let info = vg::ImageInfo::new(
            (width, height),
            vg::ColorType::RGBA8888,
            vg::AlphaType::Premul,
            None,
        );
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        assert!(image.read_pixels(&info, &mut pixels, (width * 4) as usize, (0, 0), vg::image::CachingHint::Disallow));

        // First tab is active Bash badge around x=[8..24], y=[7..20] -> has green (#A6E3A1 / #1B3328)
        let mut bash_green_pixels = 0usize;
        for y in 7..=20 {
            for x in 8..=24 {
                let off = ((y * width + x) * 4) as usize;
                let (r, g, b) = (pixels[off], pixels[off + 1], pixels[off + 2]);
                if g > r && g > b && g >= 0x30 {
                    bash_green_pixels += 1;
                }
            }
        }
        assert!(bash_green_pixels > 10, "expected green pixels in bash icon, got {bash_green_pixels}");

        // Second tab starts at x=220 (max_tab_w = 220), inactive PowerShell badge around x=[228..244], y=[7..20] -> has blue (#1E3A5F / #3B5B8A)
        let mut ps_blue_pixels = 0usize;
        for y in 7..=20 {
            for x in 228..=244 {
                let off = ((y * width + x) * 4) as usize;
                let (r, g, b) = (pixels[off], pixels[off + 1], pixels[off + 2]);
                if b > r && b > g && b >= 0x50 {
                    ps_blue_pixels += 1;
                }
            }
        }
        assert!(ps_blue_pixels > 10, "expected blue pixels in powershell icon, got {ps_blue_pixels}");
    }
}

mod system_menu_tests {
    use crate::config::Config;
    use crate::ensure_config_file_exists;
    use crate::system_menu::{IDM_EDIT_CONFIG, is_edit_config_syscommand, select_ico_entry};

    #[test]
    fn ico_entry_selection_picks_appropriate_resolution() {
        let ico = include_bytes!("../assets/icon.ico");
        let e16 = select_ico_entry(ico, 16).expect("16px entry");
        let e32 = select_ico_entry(ico, 32).expect("32px entry");
        let e48 = select_ico_entry(ico, 48).expect("48px entry");
        let e256 = select_ico_entry(ico, 256).expect("256px entry");
        assert!(!e16.is_empty());
        assert!(e32.len() > e16.len());
        assert!(e48.len() > e32.len());
        assert!(e256.len() > e48.len());
    }
    #[test]
    fn syscommand_id_matches_masked_wparam() {
        const {
            assert!(IDM_EDIT_CONFIG < 0xF000);
            assert!(IDM_EDIT_CONFIG & 0xFFF0 == IDM_EDIT_CONFIG);
        }
        assert!(is_edit_config_syscommand(IDM_EDIT_CONFIG));
        assert!(is_edit_config_syscommand(IDM_EDIT_CONFIG | 0x0003));
        assert!(!is_edit_config_syscommand(0xF060)); // SC_CLOSE
        assert!(!is_edit_config_syscommand(IDM_EDIT_CONFIG + 0x10));
    }

    #[test]
    fn ensure_config_file_exists_creates_when_missing_and_preserves_existing() {
        let path = std::env::temp_dir()
            .join(format!("newterm-edit-config-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let cfg = Config::default();
        ensure_config_file_exists(&path, &cfg).expect("create missing config");
        let created = std::fs::read_to_string(&path).expect("read created config");
        let parsed: Config = serde_json::from_str(&created).expect("valid JSON");
        assert_eq!(parsed.font_size, cfg.font_size);

        let custom = r#"{"font_size": 21.0, "default_shell": 2}"#;
        std::fs::write(&path, custom).expect("write custom config");
        ensure_config_file_exists(&path, &cfg).expect("preserve existing config");
        let after = std::fs::read_to_string(&path).expect("read preserved config");
        assert_eq!(after, custom);

        let _ = std::fs::remove_file(&path);
    }
}
mod vt_tests {
    use vizia::prelude::{Code, Modifiers};

    use crate::input;
    use crate::vt::{ScrollViewport, VtTerminal};

    #[test]
    fn osc7_tracks_pwd_and_scroll_viewport_moves_offset() {
        let mut term = VtTerminal::new(40, 4, 50);
        term.vt_write(b"\x1b]7;file://host/home/user/proj\x07");
        assert_eq!(term.pwd(), "file://host/home/user/proj");

        term.vt_write(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n");
        let bottom = term.viewport_top_y();
        assert!(bottom > 0);
        term.scroll_viewport(ScrollViewport::Top);
        assert_eq!(term.viewport_top_y(), 0);
        term.scroll_viewport(ScrollViewport::Bottom);
        assert_eq!(term.viewport_top_y(), bottom);
    }

    #[test]
    fn snapshot_tail_text_caps_at_4kb_on_utf8_and_line_boundary() {
        let mut term = VtTerminal::new(100, 10, 500);
        // Write > 6KB of multi-line UTF-8 text (including multi-byte characters).
        for i in 0..140 {
            let line = format!("line-{i:03} café — {}\r\n", "x".repeat(40));
            term.vt_write(line.as_bytes());
        }
        let snap = term.snapshot_tail_text(4096);
        assert!(snap.len() <= 4096, "expected <= 4096 bytes, got {}", snap.len());
        assert!(snap.starts_with("line-"), "expected clean line start, got: {:?}", &snap[..snap.len().min(40)]);
        assert!(!snap.contains("line-000"), "oldest line should be dropped");
        assert!(snap.contains("line-139"), "newest line should be kept");
    }
    #[test]
    fn encode_key_down_and_bracketed_paste() {
        let mut term = VtTerminal::new(40, 5, 50);
        assert_eq!(input::encode_key_down(Code::ArrowUp, Modifiers::empty(), &mut term), b"\x1b[A");
        assert_eq!(input::encode_key_down(Code::KeyC, Modifiers::CTRL, &mut term), b"\x03");
        assert_eq!(input::encode_key_down(Code::Tab, Modifiers::SHIFT, &mut term), b"\x1b[Z");
        assert_eq!(input::encode_paste("a\nb", &mut term), b"a\rb");

        // Enable DEC mode 2004 (bracketed paste) and DECCKM (app cursor).
        term.vt_write(b"\x1b[?2004h\x1b[?1h");
        assert!(term.bracketed_paste());
        assert!(term.app_cursor());
        assert_eq!(input::encode_key_down(Code::ArrowUp, Modifiers::empty(), &mut term), b"\x1bOA");
        assert_eq!(input::encode_paste("a\x1b[201~b\nc", &mut term), b"\x1b[200~ab\rc\x1b[201~");
    }
}