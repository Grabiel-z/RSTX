use std::{
    collections::HashMap,
    ops::Range as StdRange,
    path::Path,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context, Result, bail};
pub use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionResponse, Diagnostic, DiagnosticSeverity,
    DocumentChanges, InlayHint, NumberOrString, OneOf, Position, Range, TextEdit, Uri,
    WorkspaceEdit,
};
use lsp_types::{GotoDefinitionResponse, Hover};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex as AsyncMutex,
};

mod client;
mod completion;
mod conversion;
mod diagnostics;
mod protocol;
mod transport;
mod workspace_edit;

#[cfg(test)]
mod tests;

pub use client::{LspClient, LspHandle};
pub use completion::{CompletionEntry, completion_entries, completion_labels, parse_snippet};

pub use conversion::{file_uri, text_change_range, uri_path, utf16_position};
pub use protocol::{
    QuickFix, SymbolEntry, definition_path_line, document_symbols_from_value, hover_text,
    inlay_hint_text, quick_fixes, references_paths,
};
pub use workspace_edit::{
    WorkspaceEditOutcome, WorkspaceResourceUpdate, apply_lsp_text_edits, apply_workspace_edit,
    prepare_rename_placeholder, workspace_edit_text_edits,
};

pub(crate) use diagnostics::process_diagnostics;
pub(crate) use protocol::{
    did_change_full_params, did_change_incremental_notification, server_request_result,
    server_supports_incremental_sync, text_position,
};
pub(crate) use transport::{
    cancel_request_notification, encode_framed_message, json_rpc_notification, read_framed_message,
};
