//! Starts `super lsp` for `.sr` files.

use zed_extension_api::{self as zed, LanguageServerId, Result, settings::LspSettings};

struct SuperExtension;

impl zed::Extension for SuperExtension {
    fn new() -> Self {
        Self
    }

    fn language_server_command(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        let settings = LspSettings::for_worktree(language_server_id.as_ref(), worktree);
        let configured = settings.ok().and_then(|settings| settings.binary);
        let (path, arguments) = match configured {
            Some(binary) => (binary.path, binary.arguments),
            None => (None, None),
        };
        let env = worktree.shell_env();
        let command = path
            .or_else(|| worktree.which("super"))
            .or_else(|| installed(&env))
            .ok_or("`super` was not found: install it, or set lsp.super-lsp.binary.path")?;
        Ok(zed::Command {
            command,
            args: arguments.unwrap_or_else(|| vec!["lsp".into()]),
            env,
        })
    }
}

/// Where the installer puts `super`. An extension cannot look at files outside of its own
/// folder, so Zed reports it if there is nothing.
fn installed(env: &[(String, String)]) -> Option<String> {
    let get = |name: &str| {
        let (_, value) = env.iter().find(|(key, value)| key == name && !value.is_empty())?;
        Some(value.clone())
    };
    let (os, _) = zed::current_platform();
    let (home, name) = match os {
        zed::Os::Windows => ("USERPROFILE", "super.exe"),
        _ => ("HOME", "super"),
    };
    let folder = get("SUPER_HOME").or_else(|| Some(format!("{}/.super", get(home)?)))?;
    Some(format!("{folder}/bin/{name}"))
}

zed::register_extension!(SuperExtension);
