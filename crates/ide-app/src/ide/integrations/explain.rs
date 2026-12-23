use std::{path::Path, process::Stdio, time::Duration};

use super::*;

pub(crate) const MAX_EXPLANATION_CHARS: usize = 64 * 1024;
pub(crate) const EXPLANATION_CACHE_LIMIT: usize = 16;
pub(crate) const EXPLAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Accepts only Rust error codes with the shape `E` plus four digits.
pub(crate) fn valid_error_code(code: &str) -> bool {
    code.len() == 5 && code.starts_with('E') && code[1..].bytes().all(|byte| byte.is_ascii_digit())
}

pub(crate) fn diagnostic_error_code(diagnostic: &ide_lsp::Diagnostic) -> Option<String> {
    match diagnostic.code.as_ref()? {
        ide_lsp::NumberOrString::String(code) => valid_error_code(code).then(|| code.clone()),
        ide_lsp::NumberOrString::Number(number) => {
            (1..=9999).contains(number).then(|| format!("E{number:04}"))
        }
    }
}

pub(crate) fn rustc_explain_program() -> PathBuf {
    std::env::var_os("RUSTC")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("rustc"))
}

pub(crate) fn truncate_explanation(text: String) -> String {
    if text.chars().count() <= MAX_EXPLANATION_CHARS {
        return text;
    }
    let mut truncated = text.chars().take(MAX_EXPLANATION_CHARS).collect::<String>();
    truncated.push_str("\n… (truncated)");
    truncated
}

pub(crate) async fn run_rustc_explain(program: &Path, code: &str) -> Result<String, String> {
    run_rustc_explain_with_timeout(program, code, EXPLAIN_TIMEOUT).await
}

pub(crate) async fn run_rustc_explain_with_timeout(
    program: &Path,
    code: &str,
    timeout: Duration,
) -> Result<String, String> {
    if !valid_error_code(code) {
        return Err("invalid error code".to_owned());
    }
    let mut command = tokio::process::Command::new(program);
    command
        .arg("--explain")
        .arg(code)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| "rustc --explain timed out".to_owned())?
        .map_err(|error| format!("could not run rustc: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        if stdout.trim().is_empty() {
            return Err("rustc returned an empty explanation".to_owned());
        }
        return Ok(truncate_explanation(stdout));
    }
    let message = if !stderr.trim().is_empty() {
        stderr
    } else {
        stdout
    };
    if message.trim().is_empty() {
        Err(format!("rustc exited with {}", output.status))
    } else {
        Err(message.trim().to_owned())
    }
}

impl RustIde {
    pub(crate) fn explain_error_code(&mut self, code: &str, cx: &mut Context<Self>) {
        let code = code.trim().to_ascii_uppercase();
        if !valid_error_code(&code) {
            self.ui.status = self.preferences.i18n.t("explain.invalid_code").to_owned();
            cx.notify();
            return;
        }
        if let Some((_, text)) = self
            .language
            .error_explanations
            .iter()
            .find(|(cached, _)| cached == &code)
            .cloned()
        {
            self.language
                .error_explanations
                .retain(|(cached, _)| cached != &code);
            self.language
                .error_explanations
                .insert(0, (code.clone(), text.clone()));
            self.show_error_explanation(&code, text, cx);
            return;
        }
        let program = rustc_explain_program();
        let task_code = code.clone();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(run_rustc_explain(&program, &task_code)).and_then(|result| result)
        });
        self.ui.status = self.preferences.i18n.t("explain.loading").to_owned();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| match result {
                Ok(text) => {
                    ide.language
                        .error_explanations
                        .retain(|(cached, _)| cached != &code);
                    ide.language
                        .error_explanations
                        .insert(0, (code.clone(), text.clone()));
                    ide.language
                        .error_explanations
                        .truncate(EXPLANATION_CACHE_LIMIT);
                    ide.show_error_explanation(&code, text, cx);
                }
                Err(error) => {
                    ide.ui.status =
                        format!("{}: {error}", ide.preferences.i18n.t("explain.failed"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn show_error_explanation(&mut self, code: &str, text: String, cx: &mut Context<Self>) {
        let title = self.preferences.i18n.t("modal.explain_error").to_owned();
        self.ui.code_view = Some(CodeView {
            title: format!("{title} · {code}"),
            subtitle: code.to_owned(),
            code: text,
            language: SourceLanguage::PlainText,
            copyable: false,
        });
        self.ui.modal = Some(Modal::CodeView);
        self.ui.query.clear();
        cx.notify();
    }

    pub(crate) fn explain_error_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let rope = tab.buffer.text();
        let cursor = tab.buffer.cursor().min(rope.len_chars());
        let line = rope.char_to_line(cursor) as u32;
        let lsp_code = self
            .language
            .lsp_diagnostics
            .iter()
            .filter(|(diagnostic_path, _)| diagnostic_path == &path)
            .flat_map(|(_, diagnostics)| diagnostics.iter())
            .find(|diagnostic| {
                diagnostic.range.start.line <= line && diagnostic.range.end.line >= line
            })
            .and_then(diagnostic_error_code);
        let cargo_code = self
            .build
            .problems
            .iter()
            .filter(|problem| {
                problem
                    .line
                    .is_some_and(|line_number| line_number == line + 1)
            })
            .find(|problem| {
                problem.file.as_deref().is_some_and(|file| {
                    let candidate = PathBuf::from(file);
                    let candidate = if candidate.is_absolute() {
                        candidate
                    } else {
                        self.workspace.root.join(candidate)
                    };
                    candidate == path
                })
            })
            .and_then(|problem| problem.code.clone())
            .filter(|code| valid_error_code(code));
        if let Some(code) = lsp_code.or(cargo_code) {
            self.explain_error_code(&code, cx);
        } else {
            self.ui.status = self.preferences.i18n.t("explain.no_diagnostic").to_owned();
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_require_e_and_four_digits() {
        assert!(valid_error_code("E0382"));
        assert!(valid_error_code("E0001"));
        assert!(!valid_error_code("E382"));
        assert!(!valid_error_code("E03820"));
        assert!(!valid_error_code("W0382"));
        assert!(!valid_error_code("E03x2"));
        assert!(!valid_error_code("E0382; rm -rf /"));
    }

    #[test]
    fn diagnostics_expose_only_rust_error_codes() {
        let diagnostic = |code: Option<ide_lsp::NumberOrString>| ide_lsp::Diagnostic {
            range: ide_lsp::Range::default(),
            severity: None,
            code,
            code_description: None,
            source: None,
            message: String::new(),
            related_information: None,
            tags: None,
            data: None,
        };
        assert_eq!(
            diagnostic_error_code(&diagnostic(Some(ide_lsp::NumberOrString::String(
                "E0382".to_owned()
            )))),
            Some("E0382".to_owned())
        );
        assert_eq!(
            diagnostic_error_code(&diagnostic(Some(ide_lsp::NumberOrString::Number(382)))),
            Some("E0382".to_owned())
        );
        assert_eq!(
            diagnostic_error_code(&diagnostic(Some(ide_lsp::NumberOrString::String(
                "clippy::all".to_owned()
            )))),
            None
        );
        assert_eq!(diagnostic_error_code(&diagnostic(None)), None);
    }

    #[test]
    fn huge_explanations_are_truncated_to_the_limit() {
        let text = "x".repeat(MAX_EXPLANATION_CHARS + 50);
        let truncated = truncate_explanation(text);
        assert!(truncated.ends_with("(truncated)"));
        assert!(truncated.chars().count() <= MAX_EXPLANATION_CHARS + 20);
        assert_eq!(truncate_explanation("short".to_owned()), "short");
    }

    #[tokio::test]
    async fn rustc_explain_validates_code_before_running_the_program() {
        let result = run_rustc_explain(Path::new("/nonexistent/rustc"), "E0382x").await;
        assert_eq!(result, Err("invalid error code".to_owned()));
    }

    #[tokio::test]
    async fn rustc_explain_reports_missing_toolchain_process() {
        let result = run_rustc_explain(Path::new("/nonexistent/rustc"), "E0382").await;
        assert!(result.unwrap_err().starts_with("could not run rustc"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rustc_explain_reports_stderr_for_unknown_codes_and_enforces_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile_dir("rstx-explain");
        let failing = dir.join("failing.sh");
        std::fs::write(
            &failing,
            "#!/bin/sh\nif [ \"$1\" = \"--explain\" ] && [ \"$2\" = \"E9999\" ]; then\n  echo 'error: no extended information for E9999' >&2\n  exit 1\nfi\nexit 2\n",
        )
        .expect("write fake rustc");
        std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755))
            .expect("make executable");
        let mut error = run_rustc_explain(&failing, "E9999").await.unwrap_err();
        for _ in 0..10 {
            if !error.contains("Text file busy") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            error = run_rustc_explain(&failing, "E9999").await.unwrap_err();
        }
        assert!(error.contains("no extended information"));

        let slow = dir.join("slow.sh");
        std::fs::write(&slow, "#!/bin/sh\nsleep 5\necho E0382\n").expect("write slow rustc");
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755))
            .expect("make executable");
        let result =
            run_rustc_explain_with_timeout(&slow, "E0382", Duration::from_millis(80)).await;
        assert_eq!(result, Err("rustc --explain timed out".to_owned()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rustc_explain_returns_official_stdout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile_dir("rstx-explain-ok");
        let program = dir.join("ok.sh");
        std::fs::write(
            &program,
            "#!/bin/sh\nif [ \"$1\" = \"--explain\" ] && [ \"$2\" = \"E0382\" ]; then\n  echo 'Error[E0382]: use of moved value'\n  exit 0\nfi\nexit 2\n",
        )
        .expect("write fake rustc");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("make executable");
        let mut result = run_rustc_explain(&program, "E0382").await;
        for _ in 0..10 {
            if !matches!(&result, Err(error) if error.contains("Text file busy")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            result = run_rustc_explain(&program, "E0382").await;
        }
        let text = result.expect("explanation");
        assert!(text.contains("use of moved value"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    fn tempfile_dir(prefix: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }
}
