//! Environments for the child processes roko spawns.
//!
//! roko loads `~/.roko/.env` and `<workdir>/.roko/.env` into its own
//! environment at startup, and those files hold provider API keys. A child
//! inherits the whole environment unless told otherwise, so a verify command,
//! an agent-written test or the agent itself could read, and spend on, every
//! key. Two policies decide what a child sees:
//!
//! - **Gate commands** (authored verify steps and build/test gates) start from
//!   an empty environment and get only allowlisted variables: system basics,
//!   locale, toolchain and proxy settings, and `ROKO_*`. Credential-looking
//!   names, values that are URLs with credentials and names roko loaded from a
//!   `.env` file are dropped even when the allowlist matches them. See
//!   [`gate_env`].
//! - **Provider CLIs** (Claude, Codex, Gemini, Cursor, Hermes, OpenClaw) and
//!   MCP servers keep their inherited environment minus every credential they
//!   do not own: provider keys, names that look like a credential
//!   (`GITHUB_TOKEN`, `AWS_SECRET_ACCESS_KEY`, `PGPASSWORD`), values that are
//!   URLs with credentials (`DATABASE_URL=postgres://user:pass@host/db`) and
//!   names roko loaded from a `.env` file. git's environment config
//!   (`GIT_CONFIG_COUNT` and its entries) reaches them whole, less the
//!   entries that carry a credential: git refuses to run on a count whose
//!   entries are not all there. See [`CredentialScrub`].
//!
//! What looks like a credential is one rule for every policy here, the log
//! scrubber and the config loader: [`is_secret_env_name`] for a variable's
//! name, [`is_secret_config_key`] for a config key, [`is_secret_env_value`]
//! for a value. A proxy variable keeps its URL whatever it holds: a child
//! needs the proxy to reach the network.
//!
//! Both accept passthrough patterns from config (`[gates] env_passthrough`,
//! `[agent] env_passthrough`): an exact name (`DATABASE_URL`) or a prefix
//! ending in `*` (`AWS_*`). A passthrough match wins over every exclusion.
//!
//! The commands agents run through roko's own tools (`bash`, `run_tests`, ACP's
//! `bash`) follow the gate policy, as verify steps do. [`apply_gate_env`],
//! [`CredentialScrub::apply`] and [`apply_credential_scrub_from`] put either
//! policy on a [`Command`]. Those commands and every agent process roko
//! spawns also carry [`AGENT_ID_ENV`] (`ROKO_AGENT_ID`), which marks them as
//! an agent's ([`mark_agent_process`]).
//!
//! **Check commands** (every command roko runs as a check: task verify steps
//! and rungs, whole-plan and post-merge regression checks, red-on-base and
//! audit re-runs) get the gate policy plus more, through one builder,
//! [`apply_check_env`] (bug-3c4600). The gate policy keeps `HOME` and `USER`,
//! so `gh` would find the person's login there and act as them: a check gets
//! `GH_CONFIG_DIR` pointing at an empty directory instead. GitHub tokens and
//! the provider keys roko loaded from a `.env` file reach it only when a
//! passthrough list names them exactly, and `[gates] strip_env` removes more.
//! A check also builds in its own checkout (bug-be2a53): an inherited
//! `CARGO_TARGET_DIR` that names a directory outside the command's is left
//! out ([`CARGO_BUILD_DIR_VARS`]), because cargo takes another checkout's
//! build of a crate in a shared target dir for this checkout's whenever this
//! checkout's copy of the crate is older.
//!
//! Neither gate nor check commands inherit cargo-llvm-cov's rustc wrapper
//! (bug-62b77a). `cargo llvm-cov` runs the tests with its own executable as
//! `RUSTC_WRAPPER` and with marker variables beside it, which neither policy
//! passes on. A nested cargo that inherits the wrapper alone calls it as a
//! `cargo llvm-cov` command, which refuses. A person's own wrapper, such as
//! sccache, stays ([`is_coverage_wrapper`]).
//!
//! **Cargo** in a child roko starts gets its job counts from one rule,
//! [`cargo_child_env`], applied by [`apply_cargo_child_policy`]: a check or
//! fix command runs at the gate job cap (`[gates] cargo_jobs`), an agent's own
//! cargo at most [`AGENT_CARGO_JOBS`] jobs without incremental builds. roko
//! sets no `RUSTC_WRAPPER` itself: a cache the person did not ask for is one
//! more thing that can break or slow a build (bug-e7dd35).
//!
//! Keeping keys out of a child's environment is moot while the child can read
//! the files they come from, so this module also lists those files: see
//! [`key_file_paths`] and [`is_key_file`].

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;

use crate::agent::ProviderKind;
use crate::config::loader::config_text_holds_secrets;
use crate::obs::scrub::holds_secret_shape;
use crate::provider_catalog;

// ---- .env names ------------------------------------------------------------

/// Names of the variables roko loaded from its `.env` files at startup.
///
/// Only names are kept; the values stay in the process environment. Both
/// child policies treat every listed name as a secret by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DotenvNames {
    listed: BTreeSet<String>,
    supplied: BTreeSet<String>,
}

impl DotenvNames {
    /// An empty record.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            listed: BTreeSet::new(),
            supplied: BTreeSet::new(),
        }
    }

    /// Record `name`, listed in a loaded `.env` file. `supplied_value` is true
    /// when the file provided the value roko now sees: the variable was unset
    /// before, or a project file replaced a different value.
    pub fn insert(&mut self, name: impl Into<String>, supplied_value: bool) {
        let name = name.into();
        if supplied_value {
            self.supplied.insert(name.clone());
        }
        self.listed.insert(name);
    }

    /// Whether any loaded `.env` file lists `name`.
    #[must_use]
    pub fn is_listed(&self, name: &str) -> bool {
        self.listed.contains(name)
    }

    /// Whether `name`'s current value came from a `.env` file rather than
    /// from the environment roko was started with.
    #[must_use]
    pub fn supplied_value(&self, name: &str) -> bool {
        self.supplied.contains(name)
    }
}

static STARTUP_DOTENV: OnceLock<DotenvNames> = OnceLock::new();

/// Record the `.env` names roko loaded at process startup. The first call
/// wins; later calls are ignored.
pub fn record_startup_dotenv(names: DotenvNames) {
    let _ = STARTUP_DOTENV.set(names);
}

/// The `.env` names recorded at startup; empty when nothing was recorded.
#[must_use]
pub fn startup_dotenv() -> &'static DotenvNames {
    static EMPTY: DotenvNames = DotenvNames::new();
    STARTUP_DOTENV.get().unwrap_or(&EMPTY)
}

// ---- Name classification ----------------------------------------------------

/// Whether `name` matches a passthrough `pattern`: an exact name, or a prefix
/// followed by `*` (`"AWS_*"`).
#[must_use]
pub fn matches_env_pattern(name: &str, pattern: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == pattern,
    }
}

fn matches_any(name: &str, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|pattern| matches_env_pattern(name, pattern.trim()))
}

/// The words that mark a name as a credential's wherever they stand: roko's
/// one list of them, with [`SECRET_ENDINGS`] and [`QUALIFIER_SEGMENTS`].
///
/// An environment variable is a credential's when one of its `_`-separated
/// words is ([`is_secret_env_name`]): the log scrubber, the env registry's
/// secret marks and every child-environment policy here go by that. A config
/// key is one when its last word is ([`is_secret_config_key`]): the config
/// fingerprint and the config loader (its redaction, its refusal of a project
/// `roko.toml` that holds a secret, the values it adds to the secret
/// scrubber) go by that. `AUTHORIZATION` is an HTTP header's name for its
/// credential, `PASS` and `PWD` are passwords (`REDIS_PASS`, `MYSQL_PWD`),
/// `PAT` a personal access token (`GITHUB_PAT`), and a `DSN` a connection
/// string that carries its password (`SENTRY_DSN`).
const SECRET_SEGMENTS: &[&str] = &[
    "KEY",
    "KEYS",
    "APIKEY",
    "AUTHORIZATION",
    "SECRETS",
    "PASS",
    "PASSWD",
    "PASSPHRASE",
    "PWD",
    "PAT",
    "DSN",
    "CREDENTIAL",
    "CREDENTIALS",
];

/// Endings that make a word a credential's, the words themselves included:
/// `TOKEN`, `AUTHTOKEN` (`npm_config__authToken`), `PASSWORD`, `PGPASSWORD`,
/// `SECRET`, `CLIENTSECRET`.
const SECRET_ENDINGS: &[&str] = &["PASSWORD", "TOKEN", "SECRET"];

/// Words that mark a variable's name as a credential's unless the name ends
/// in one of [`SETTING_WORDS`], because they qualify settings about a
/// credential as often as the credential itself. `BASIC_AUTH`,
/// `NPM_CONFIG__AUTH`, `DOCKER_AUTH_CONFIG` and `SESSION_COOKIE` hold one;
/// `SSH_AUTH_SOCK`, `KEYCLOAK_AUTH_URL`, `AUTH_MODE` and
/// `CARGO_REGISTRIES_PRIVATE_INDEX` say where one is or how it is used. A
/// key, a token or a password is never a setting, so the words of
/// [`SECRET_SEGMENTS`] take no such exception. A config key's name does not
/// count them ([`is_secret_config_key`]).
const QUALIFIER_SEGMENTS: &[&str] = &["AUTH", "COOKIE", "PRIVATE"];

/// Last words that make a name with a [`QUALIFIER_SEGMENTS`] word a setting
/// about a credential rather than one: where it is (`URL` to `REGISTRY`),
/// whose it is (`USER` to `ID`), or how it is used (`ENABLED` to `METHOD`).
const SETTING_WORDS: &[&str] = &[
    "URL", "URI", "HOST", "DOMAIN", "ENDPOINT", "PORT", "IP", "SOCK", "SOCKET", "PATH", "DIR",
    "FILE", "INDEX", "REGISTRY", "USER", "USERNAME", "NAME", "ID", "ENABLED", "DISABLED", "MODE",
    "TYPE", "METHOD",
];

/// Names that are no credential's although a word of theirs is: the shell's
/// working directories.
const NOT_SECRET_NAMES: &[&str] = &["PWD", "OLDPWD"];

/// Word pairs that mark a config key as a credential's wherever they stand in
/// it ([`is_secret_config_key`]): `api_key_prod`, `private_key_hex`.
const SECRET_CONFIG_PAIRS: &[(&str, &str)] =
    &[("private", "key"), ("api", "key"), ("auth", "token")];

/// Whether `name` looks like it holds a credential, in any case: one of its
/// `_`-separated words is one of [`SECRET_SEGMENTS`] or ends in one of
/// [`SECRET_ENDINGS`] (`OPENAI_API_KEY`, `CARGO_REGISTRY_TOKEN`,
/// `ROKO_SECRET_LLM_ANTHROPIC`, `npm_config__authToken`, `PGPASSWORD`,
/// `MYSQL_PWD`, `GITHUB_PAT`), or one is one of [`QUALIFIER_SEGMENTS`] and the
/// name does not end in one of [`SETTING_WORDS`] (`NPM_CONFIG__AUTH`, but not
/// `SSH_AUTH_SOCK`). [`NOT_SECRET_NAMES`] never do, nor does git's
/// `GIT_CONFIG_KEY_<i>`, whose `KEY` is git's word for the config key it
/// names (`safe.directory`); what it names is judged as git config is
/// ([`CredentialScrub::git_config_env`]).
///
/// The value counts too: a variable holding a URL with credentials is kept
/// from children as well ([`is_secret_env_value`]).
#[must_use]
pub fn is_secret_env_name(name: &str) -> bool {
    if NOT_SECRET_NAMES
        .iter()
        .any(|exempt| name.eq_ignore_ascii_case(exempt))
        || is_git_config_entry(name, GIT_CONFIG_KEY)
    {
        return false;
    }
    let setting = name.rsplit('_').next().is_some_and(is_setting_word);
    name.split('_')
        .any(|word| is_secret_word(word) || (!setting && is_qualifier_word(word)))
}

/// Whether the config key `key` holds a credential.
///
/// It does when its last `_`- or `-`-separated word is one of
/// [`SECRET_SEGMENTS`] or ends in one of [`SECRET_ENDINGS`], in any case
/// (`api_key`, `api_keys`, `auth_token`, `client_secret`, `password`,
/// `passphrase`, `secrets`, `db_pass`, `sentry_dsn`, an `X-Api-Key` header),
/// when it holds one of [`SECRET_CONFIG_PAIRS`] anywhere and does not end in
/// `env` (`api_key_prod`, `private_key_hex`), or when it is a provider's
/// `extra_headers`, whose values carry bearer tokens. A key written as an
/// environment variable (`GITHUB_TOKEN` or `ROKO_SECRET_LLM_ANTHROPIC` in an
/// `env` table) is judged as one, by [`is_secret_env_name`]. A key that only
/// mentions such a word names a setting: `max_output_tokens`,
/// `role_token_budgets`, and `api_key_env`, which names the variable that
/// holds a key. [`QUALIFIER_SEGMENTS`] do not count here: `auth` names the
/// `[serve.auth]` table, whose settings the config fingerprint must hash.
#[must_use]
pub fn is_secret_config_key(key: &str) -> bool {
    if key.eq_ignore_ascii_case("extra_headers") {
        return true;
    }
    let env_shaped = key.bytes().any(|byte| byte.is_ascii_uppercase())
        && !key.bytes().any(|byte| byte.is_ascii_lowercase());
    if env_shaped {
        return is_secret_env_name(key);
    }
    let words: Vec<&str> = key.split(['_', '-']).collect();
    let last = words.last().copied().unwrap_or(key);
    if is_secret_word(last) {
        return true;
    }
    !last.eq_ignore_ascii_case("env")
        && words.windows(2).any(|pair| {
            SECRET_CONFIG_PAIRS.iter().any(|(first, second)| {
                pair[0].eq_ignore_ascii_case(first) && pair[1].eq_ignore_ascii_case(second)
            })
        })
}

/// Whether `word` is one of [`SECRET_SEGMENTS`] or ends in one of
/// [`SECRET_ENDINGS`], in any case.
fn is_secret_word(word: &str) -> bool {
    SECRET_SEGMENTS
        .iter()
        .any(|secret| word.eq_ignore_ascii_case(secret))
        || SECRET_ENDINGS.iter().any(|ending| {
            word.len() >= ending.len()
                && word.as_bytes()[word.len() - ending.len()..]
                    .eq_ignore_ascii_case(ending.as_bytes())
        })
}

/// Whether `word` is one of [`QUALIFIER_SEGMENTS`], in any case.
fn is_qualifier_word(word: &str) -> bool {
    QUALIFIER_SEGMENTS
        .iter()
        .any(|qualifier| word.eq_ignore_ascii_case(qualifier))
}

/// Whether `word` is one of [`SETTING_WORDS`], in any case.
fn is_setting_word(word: &str) -> bool {
    SETTING_WORDS
        .iter()
        .any(|setting| word.eq_ignore_ascii_case(setting))
}

/// Whether `value` is a URL that carries credentials: one with a userinfo
/// part before its host (`postgres://user:pass@host/db`,
/// `https://token@host/repo`), the place a connection string keeps its
/// password or token. roko's one test of a value: a `.env` entry holding
/// such a URL is a secret for the log scrubber, which also redacts the value
/// of every variable of roko's environment that holds one, and children do
/// not inherit a variable holding one ([`is_secret_env_value`]).
#[must_use]
pub fn is_credential_url(value: &str) -> bool {
    value.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

/// Whether the variable `name`, holding `value`, keeps a credential in its
/// value that a child does not inherit: a URL with credentials
/// ([`is_credential_url`]) in any variable but a proxy's, whose last word is
/// `PROXY` (`HTTPS_PROXY`, `all_proxy`, `CARGO_HTTP_PROXY`). A proxy URL's
/// credentials are how every process the person runs reaches the network,
/// so a child keeps them; the log scrubber still redacts the URL.
#[must_use]
pub fn is_secret_env_value(name: &str, value: &OsStr) -> bool {
    let proxy = name
        .rsplit('_')
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("PROXY"));
    !proxy && is_credential_url(&value.to_string_lossy())
}

// ---- Gate commands ---------------------------------------------------------

/// Variables a gate command inherits by exact name.
const GATE_ENV_NAMES: &[&str] = &[
    // System, shell and terminal.
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "TMPDIR",
    "TZ",
    "CI",
    "NO_COLOR",
    "FORCE_COLOR",
    "CLICOLOR",
    "CLICOLOR_FORCE",
    // Locale (plus `LC_*` below).
    "LANG",
    "LANGUAGE",
    // Toolchains and native builds.
    "RUSTFLAGS",
    "RUSTDOCFLAGS",
    "VIRTUAL_ENV",
    "JAVA_HOME",
    "SDKROOT",
    "DEVELOPER_DIR",
    "MACOSX_DEPLOYMENT_TARGET",
    "CC",
    "CXX",
    "AR",
    "LD",
    "CFLAGS",
    "CXXFLAGS",
    "CPPFLAGS",
    "LDFLAGS",
    "LIBRARY_PATH",
    "CPATH",
    "LD_LIBRARY_PATH",
    "LIBCLANG_PATH",
    "LLVM_CONFIG_PATH",
    "PROTOC",
    "PROTOC_INCLUDE",
    // Network proxies.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    // Windows equivalents of the system basics.
    "TEMP",
    "TMP",
    "USERPROFILE",
    "SYSTEMROOT",
    "COMSPEC",
    "PATHEXT",
    "WINDIR",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "SYSTEMDRIVE",
    "HOMEDRIVE",
    "HOMEPATH",
    "USERNAME",
];

/// Variables a gate command inherits by prefix.
const GATE_ENV_PREFIXES: &[&str] = &[
    "LC_",
    "XDG_",
    "CARGO_",
    "RUSTUP_",
    "RUSTC",
    "RUST_",
    "SCCACHE_",
    "NODE_",
    "NPM_",
    "npm_config_",
    "NVM_",
    "PNPM_",
    "YARN_",
    "GO",
    "CGO_",
    "PYTHON",
    "PKG_CONFIG",
    "CMAKE_",
    "OPENSSL_",
    "SSL_CERT_",
    "ROKO_",
];

/// Prefixes that look like a toolchain prefix but are not (`GO` vs `GOOGLE_*`).
const GATE_ENV_PREFIX_EXCEPTIONS: &[&str] = &["GOOGLE"];

/// Whether the default gate allowlist admits `name`, before the credential
/// and `.env` exclusions apply.
#[must_use]
pub fn gate_env_allowlisted(name: &str) -> bool {
    // Windows environment names are case-insensitive (`Path`, `SystemRoot`).
    let upper;
    let name = if cfg!(windows) {
        upper = name.to_ascii_uppercase();
        upper.as_str()
    } else {
        name
    };
    GATE_ENV_NAMES.contains(&name)
        || (GATE_ENV_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && !GATE_ENV_PREFIX_EXCEPTIONS
                .iter()
                .any(|prefix| name.starts_with(prefix)))
}

/// Whether a gate command inherits `name`, holding `value`: it matches
/// `passthrough`, or it is allowlisted, looks like no credential by its name
/// ([`is_secret_env_name`]) or its value ([`is_secret_env_value`]), and was
/// not loaded from a `.env` file.
#[must_use]
pub fn gate_env_keeps(
    name: &str,
    value: &OsStr,
    passthrough: &[String],
    dotenv: &DotenvNames,
) -> bool {
    if matches_any(name, passthrough) {
        return true;
    }
    !dotenv.is_listed(name)
        && !is_secret_env_name(name)
        && !is_secret_env_value(name, value)
        && gate_env_allowlisted(name)
}

/// The variables cargo runs rustc through.
const RUSTC_WRAPPER_VARS: &[&str] = &["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"];

/// The executable `cargo llvm-cov` names as the rustc wrapper of the cargo it
/// runs (cargo-llvm-cov's `src/wrapper.rs`).
const LLVM_COV_EXE: &str = "cargo-llvm-cov";

/// Whether `name`, holding `value`, is cargo-llvm-cov's rustc wrapper
/// (bug-62b77a): a rustc wrapper variable whose program is cargo-llvm-cov,
/// however its path is written.
///
/// It works as a wrapper only with the marker variables `cargo llvm-cov` sets
/// beside it (`__CARGO_LLVM_COV_RUSTC_WRAPPER*`), which no allowlist here
/// admits. A nested cargo that inherits the wrapper alone calls it as a
/// `cargo llvm-cov` command, which refuses ("expected subcommand
/// 'llvm-cov'"), so gate and check commands leave it out. Any other wrapper,
/// such as a person's sccache, is not this.
#[must_use]
pub fn is_coverage_wrapper(name: &str, value: &OsStr) -> bool {
    let wrapper_var = RUSTC_WRAPPER_VARS.iter().any(|var| {
        if cfg!(windows) {
            var.eq_ignore_ascii_case(name)
        } else {
            *var == name
        }
    });
    if !wrapper_var {
        return false;
    }
    let value = value.to_string_lossy();
    let program = value.rsplit(&['/', '\\'][..]).next().unwrap_or_default();
    program.strip_suffix(".exe").unwrap_or(program) == LLVM_COV_EXE
}

/// The environment a gate command inherits from `parent` (roko's own
/// environment in production): the entries [`gate_env_keeps`] admits, less
/// cargo-llvm-cov's rustc wrapper ([`is_coverage_wrapper`]). The caller
/// clears the child's environment first and adds the gate's explicit
/// variables afterwards.
pub fn gate_env<V: AsRef<OsStr>>(
    parent: impl IntoIterator<Item = (String, V)>,
    passthrough: &[String],
    dotenv: &DotenvNames,
) -> Vec<(String, V)> {
    parent
        .into_iter()
        .filter(|(name, value)| {
            gate_env_keeps(name, value.as_ref(), passthrough, dotenv)
                && !is_coverage_wrapper(name, value.as_ref())
        })
        .collect()
}

// ---- Provider CLIs ---------------------------------------------------------

/// LLM provider credentials roko knows by name, besides the keys in the
/// [provider catalog](crate::provider_catalog).
pub const PROVIDER_KEY_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "PERPLEXITY_API_KEY",
    "CEREBRAS_API_KEY",
    "MOONSHOT_API_KEY",
    "ZAI_API_KEY",
    "OPENROUTER_API_KEY",
    "GROQ_API_KEY",
    "MISTRAL_API_KEY",
    "DEEPSEEK_API_KEY",
    "XAI_API_KEY",
    "TOGETHER_API_KEY",
    "FIREWORKS_API_KEY",
    "CURSOR_API_KEY",
];

/// Whether `name` is a known LLM provider credential.
#[must_use]
pub fn is_provider_key_var(name: &str) -> bool {
    PROVIDER_KEY_VARS.contains(&name)
        || provider_catalog::catalog()
            .iter()
            .any(|entry| !entry.api_key_env.is_empty() && entry.api_key_env == name)
}

/// The credentials a provider CLI reads itself when the user runs it
/// directly. Hermes and OpenClaw route to many providers from their own
/// configuration, so every known key counts as theirs.
const fn native_credentials(kind: ProviderKind) -> &'static [&'static str] {
    match kind {
        ProviderKind::ClaudeCli => &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ],
        ProviderKind::CodexCli => &["OPENAI_API_KEY", "CODEX_API_KEY"],
        ProviderKind::GeminiCli => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        ProviderKind::CursorCli | ProviderKind::CursorAcp => &["CURSOR_API_KEY"],
        ProviderKind::Hermes | ProviderKind::OpenClaw => PROVIDER_KEY_VARS,
        ProviderKind::AnthropicApi
        | ProviderKind::OpenAiCompat
        | ProviderKind::PerplexityApi
        | ProviderKind::GeminiApi
        | ProviderKind::CerebrasApi => &[],
    }
}

/// Which inherited credentials a provider CLI subprocess loses.
///
/// A provider CLI keeps its inherited environment except for:
/// - known LLM provider keys ([`is_provider_key_var`]),
/// - every name that looks like a credential ([`is_secret_env_name`]), known
///   to roko or not: `GITHUB_TOKEN`, `AWS_SECRET_ACCESS_KEY`,
///   `STRIPE_SECRET_KEY`, `PGPASSWORD`, and roko's own `ROKO_*` credentials
///   such as a serve admin key,
/// - every variable whose value is a URL with credentials
///   ([`is_secret_env_value`]): `DATABASE_URL=postgres://user:pass@host/db`,
/// - every entry of git's environment config that carries a credential, and
///   whatever of that config git would not read ([`Self::git_config_env`]),
///   and
/// - every name roko loaded from a `.env` file.
///
/// Two exemptions apply. Names matching a `keep` pattern stay (the
/// provider's `api_key_env`, `[agent] env_passthrough`, variables an MCP
/// config the agent receives refers to). The CLI's own credentials stay when
/// they came from the environment roko was started with rather than from
/// roko's `.env` files: a user's exported `ANTHROPIC_API_KEY` still reaches
/// `claude` exactly as it would without roko, while a key only roko loaded
/// does not.
///
/// A CLI that reads another credential itself, such as Claude Code on
/// Bedrock or Vertex reading `AWS_*` or `GOOGLE_APPLICATION_CREDENTIALS`,
/// gets it when `[agent] env_passthrough` names it.
///
/// The default policy, with no owner, is the one MCP servers get. The names
/// a policy strips are logged at debug, each once per process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialScrub {
    owner: Option<ProviderKind>,
    keep: Vec<String>,
}

impl CredentialScrub {
    /// The policy for a subprocess of provider `kind`.
    #[must_use]
    pub fn for_kind(kind: ProviderKind) -> Self {
        Self {
            owner: Some(kind),
            keep: Vec::new(),
        }
    }

    /// Keep variables matching `pattern` (an exact name or `PREFIX*`).
    #[must_use]
    pub fn keep(mut self, pattern: impl Into<String>) -> Self {
        let pattern = pattern.into();
        if !pattern.trim().is_empty() {
            self.keep.push(pattern);
        }
        self
    }

    /// Keep variables matching any of `patterns`.
    #[must_use]
    pub fn keep_all<I, S>(self, patterns: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        patterns.into_iter().fold(self, Self::keep)
    }

    /// Whether the subprocess loses the inherited variable `name`, holding
    /// `value`, for what it holds. One of git's environment config variables
    /// it gets only as part of that config ([`Self::git_config_env`]).
    #[must_use]
    pub fn strips(&self, name: &str, value: impl AsRef<OsStr>, dotenv: &DotenvNames) -> bool {
        let value = value.as_ref();
        let credential = is_provider_key_var(name)
            || is_secret_env_name(name)
            || is_secret_env_value(name, value)
            || (is_git_config_var(name) && git_config_holds_credential(value))
            || dotenv.is_listed(name);
        if !credential || matches_any(name, &self.keep) {
            return false;
        }
        let own_credential = self
            .owner
            .is_some_and(|kind| native_credentials(kind).contains(&name));
        !(own_credential && !dotenv.supplied_value(name))
    }

    /// git's environment config as a subprocess of this policy gets it from
    /// `inherited`, and the names of the entries it loses for what they hold.
    ///
    /// git (2.31 and later) reads `GIT_CONFIG_COUNT` config entries from the
    /// environment, entry `i` the key `GIT_CONFIG_KEY_<i>` names and the
    /// value `GIT_CONFIG_VALUE_<i>` holds, and refuses to run, every command,
    /// while an entry it counts is missing ("missing config key"). CI systems,
    /// containers and wrappers set `safe.directory`, `url.<base>.insteadOf`
    /// or `http.extraHeader` this way, and the last two may carry a
    /// credential. So the subprocess gets the config whole or not at all:
    /// the entries neither of whose variables this policy strips
    /// ([`Self::strips`]), numbered again from 0 in their order, with their
    /// count (bug-adf799). It gets none of it when the count is stripped
    /// itself or git could not read it (no number, or an entry it counts is
    /// missing), and never a variable git would not read: an entry at or
    /// past the count, or one with no count.
    fn git_config_env(
        &self,
        inherited: &[(String, OsString)],
        dotenv: &DotenvNames,
    ) -> (Vec<(String, OsString)>, Vec<String>) {
        let lookup = |name: &str| {
            inherited
                .iter()
                .find_map(|(inherited, value)| (inherited == name).then_some(value))
        };
        let Some(count) = lookup(GIT_CONFIG_COUNT) else {
            return (Vec::new(), Vec::new());
        };
        if self.strips(GIT_CONFIG_COUNT, count, dotenv) {
            return (Vec::new(), vec![GIT_CONFIG_COUNT.to_string()]);
        }
        let Some(count) = count.to_str().and_then(|count| count.parse::<usize>().ok()) else {
            return (Vec::new(), Vec::new());
        };
        let mut entries = Vec::new();
        let mut lost = Vec::new();
        for index in 0..count {
            let key_name = format!("{GIT_CONFIG_KEY}{index}");
            let value_name = format!("{GIT_CONFIG_VALUE}{index}");
            let (Some(key), Some(value)) = (lookup(&key_name), lookup(&value_name)) else {
                return (Vec::new(), Vec::new());
            };
            if self.strips(&key_name, key, dotenv) || self.strips(&value_name, value, dotenv) {
                lost.extend([key_name, value_name]);
            } else {
                entries.push((key, value));
            }
        }
        let mut env = Vec::with_capacity(2 * entries.len() + 1);
        if !entries.is_empty() {
            env.push((
                GIT_CONFIG_COUNT.to_string(),
                entries.len().to_string().into(),
            ));
        }
        for (index, (key, value)) in entries.into_iter().enumerate() {
            env.push((format!("{GIT_CONFIG_KEY}{index}"), key.clone()));
            env.push((format!("{GIT_CONFIG_VALUE}{index}"), value.clone()));
        }
        (env, lost)
    }
}

/// The variable that counts the config entries git reads from the
/// environment ([`CredentialScrub::git_config_env`]).
const GIT_CONFIG_COUNT: &str = "GIT_CONFIG_COUNT";
/// The prefix of the variable that names entry `i`'s key: `GIT_CONFIG_KEY_<i>`.
const GIT_CONFIG_KEY: &str = "GIT_CONFIG_KEY_";
/// The prefix of the variable that holds entry `i`'s value: `GIT_CONFIG_VALUE_<i>`.
const GIT_CONFIG_VALUE: &str = "GIT_CONFIG_VALUE_";

/// Whether `name` is `prefix` and a decimal index, as git names an entry's
/// variables.
fn is_git_config_entry(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Whether `name` is one of git's environment config variables: the count,
/// or an entry's key or value.
fn is_git_config_var(name: &str) -> bool {
    name == GIT_CONFIG_COUNT
        || is_git_config_entry(name, GIT_CONFIG_KEY)
        || is_git_config_entry(name, GIT_CONFIG_VALUE)
}

/// Whether `text`, a key or a value of git's environment config, carries a
/// credential other than a URL's ([`is_secret_env_value`] finds those): one
/// of roko's credential formats ([`holds_secret_shape`]: `ghp_…`, a JWT, a
/// PEM key), or an HTTP header whose name is a credential's
/// ([`is_secret_config_key`]: `Authorization`, `X-Api-Key`), the way
/// `http.extraHeader` carries one (`AUTHORIZATION: basic …`).
fn git_config_holds_credential(text: &OsStr) -> bool {
    let text = text.to_string_lossy();
    holds_secret_shape(&text)
        || text.split_once(':').is_some_and(|(header, _)| {
            let header = header.trim();
            !header.is_empty()
                && header
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                && is_secret_config_key(header)
        })
}

// ---- Commands --------------------------------------------------------------

/// roko's own environment: what a child inherits from in production.
/// Variables whose names are not Unicode are left out.
#[must_use]
pub fn process_env() -> Vec<(String, OsString)> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
        .collect()
}

// ---- Gate command limits ----------------------------------------------------

/// How hard a gate command may push the machine: `[gates] cargo_jobs` and
/// `[gates] nice` (bug-b3849c). A run's checks share the machine with the
/// person using it, and a whole-workspace build of a large Cargo workspace
/// otherwise takes every core for tens of minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateLimits {
    /// What `CARGO_BUILD_JOBS` (the jobs a cargo build runs at once) and
    /// `RUST_TEST_THREADS` (the tests a test binary runs at once) say, unless
    /// the command already sets them. `None`: no cap.
    pub cargo_jobs: Option<usize>,
    /// The niceness a gate command runs at: one roko would start less nice
    /// is raised to it. 0 leaves the priority alone.
    pub nice: i32,
}

impl GateLimits {
    /// The default niceness of a gate command.
    pub const DEFAULT_NICE: i32 = 10;

    /// The default job cap: half the CPUs, at least 2.
    #[must_use]
    pub fn default_cargo_jobs() -> usize {
        let cpus = std::thread::available_parallelism().map_or(2, std::num::NonZeroUsize::get);
        (cpus / 2).max(2)
    }
}

impl Default for GateLimits {
    fn default() -> Self {
        Self {
            cargo_jobs: Some(Self::default_cargo_jobs()),
            nice: Self::DEFAULT_NICE,
        }
    }
}

static GATE_LIMITS: Mutex<Option<GateLimits>> = Mutex::new(None);

/// Make `limits` the limits of the gate commands this process starts from
/// now on. A plan run sets its workspace's `[gates]` limits before anything
/// runs.
pub fn set_gate_limits(limits: GateLimits) {
    *GATE_LIMITS.lock() = Some(limits);
}

/// The limits gate commands start with: the ones [`set_gate_limits`] set
/// last, else [`GateLimits::default`].
#[must_use]
pub fn gate_limits() -> GateLimits {
    GATE_LIMITS.lock().unwrap_or_default()
}

// ---- Cargo in roko's children ----------------------------------------------

/// Which of roko's children a cargo environment is for ([`cargo_child_env`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CargoChild {
    /// A check command (a verify step, a rung, a regression, red-on-base or
    /// audit check) or a fix command roko runs on task code (`cargo fix`,
    /// `cargo fmt`).
    Check,
    /// An agent's own process (a provider CLI), whose tools build and test
    /// with cargo while other agents do the same in their worktrees.
    Agent,
}

/// The most jobs an agent's own cargo builds run at once. Several agents
/// build at once, and the gate cap holds for one command, so an agent gets
/// at most this many even when the cap is higher or off.
pub const AGENT_CARGO_JOBS: usize = 2;

/// What roko gives cargo's environment in a child of kind `child`, under
/// `limits` (`[gates] cargo_jobs`), as `(name, value)` pairs:
///
/// - a check: `CARGO_BUILD_JOBS` and `RUST_TEST_THREADS` at the job cap, and
///   nothing when the cap is off;
/// - an agent: `CARGO_BUILD_JOBS` at the job cap but at most
///   [`AGENT_CARGO_JOBS`], and `CARGO_INCREMENTAL=0`: an attempt's worktree
///   goes away with it, so incremental artifacts only fill the disk.
///
/// There is no `RUSTC_WRAPPER` among them, for either kind: roko never turns
/// on a compiler cache. A person's own wrapper, such as sccache, reaches the
/// child where its environment policy passes it on, and cargo-llvm-cov's
/// never does ([`is_coverage_wrapper`]).
#[must_use]
pub fn cargo_child_env(limits: &GateLimits, child: CargoChild) -> Vec<(&'static str, String)> {
    match child {
        CargoChild::Check => limits.cargo_jobs.map_or_else(Vec::new, |jobs| {
            vec![
                ("CARGO_BUILD_JOBS", jobs.to_string()),
                ("RUST_TEST_THREADS", jobs.to_string()),
            ]
        }),
        CargoChild::Agent => {
            let jobs = limits
                .cargo_jobs
                .map_or(AGENT_CARGO_JOBS, |jobs| jobs.min(AGENT_CARGO_JOBS));
            vec![
                ("CARGO_BUILD_JOBS", jobs.to_string()),
                ("CARGO_INCREMENTAL", "0".to_string()),
            ]
        }
    }
}

/// Put [`cargo_child_env`] on `cmd`, each variable unless `cmd` already sets
/// (or removes) it, so a value in the command's own environment wins: one a
/// check inherits through its allowlist, or one an agent's `[agent] env`
/// sets. A check's niceness is its runner's to apply: it takes a hook in the
/// child (`roko_gate::throttle`).
pub fn apply_cargo_child_policy(cmd: &mut Command, limits: &GateLimits, child: CargoChild) {
    for (name, value) in cargo_child_env(limits, child) {
        if !cmd.get_envs().any(|(set, _)| set == name) {
            cmd.env(name, value);
        }
    }
}

/// Give `cmd` the variables of `inherited` that [`gate_env`] admits, in place
/// of the environment it would inherit. Variables already set on `cmd` stay.
///
/// Gate commands start this way, and so do the commands agents run through
/// roko's own tools: both run code an agent wrote. `inherited` is roko's own
/// environment ([`process_env`]) in production; tests pass their own.
/// `passthrough` is `[gates] env_passthrough` for gates and
/// `[agent] env_passthrough` for tool commands.
pub fn apply_gate_env(
    cmd: &mut Command,
    inherited: impl IntoIterator<Item = (String, OsString)>,
    passthrough: &[String],
) {
    let explicit = explicit_env(cmd);
    cmd.env_clear();
    cmd.envs(gate_env(inherited, passthrough, startup_dotenv()));
    restore_env(cmd, explicit);
}

impl CredentialScrub {
    /// Remove from `cmd` the variables of roko's own environment this policy
    /// strips, and give it git's environment config whole
    /// ([`Self::git_config_env`]). Variables set or removed explicitly on
    /// `cmd` stay as they are.
    pub fn apply(&self, cmd: &mut Command) {
        let explicit: BTreeSet<OsString> = cmd
            .get_envs()
            .map(|(name, _)| name.to_os_string())
            .collect();
        let inherited = |name: &str| !explicit.contains(OsStr::new(name));
        let dotenv = startup_dotenv();
        let parent = process_env();
        let (git_config, git_lost) = self.git_config_env(&parent, dotenv);
        let mut stripped = Vec::new();
        for (name, value) in &parent {
            if !inherited(name) {
                continue;
            }
            if is_git_config_var(name) {
                cmd.env_remove(name);
            } else if self.strips(name, value, dotenv) {
                cmd.env_remove(name);
                stripped.push(name.as_str());
            }
        }
        log_stripped(
            stripped
                .into_iter()
                .chain(git_lost.iter().map(String::as_str)),
        );
        for (name, value) in git_config {
            if inherited(&name) {
                cmd.env(name, value);
            }
        }
    }
}

/// Log at debug the inherited variables a [`CredentialScrub`] kept out of a
/// child, each name once per process. Names only, never values.
fn log_stripped<'a>(names: impl IntoIterator<Item = &'a str>) {
    static LOGGED: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    let fresh: Vec<&str> = {
        let mut logged = LOGGED.get_or_init(|| Mutex::new(BTreeSet::new())).lock();
        names
            .into_iter()
            .filter(|name| logged.insert((*name).to_string()))
            .collect()
    };
    if !fresh.is_empty() {
        tracing::debug!(
            names = %fresh.join(","),
            "inherited credentials kept out of a child process"
        );
    }
}

/// Give `cmd` the variables of `inherited` that `scrub` keeps, and git's
/// environment config whole ([`CredentialScrub::git_config_env`]), in place
/// of the environment it would inherit. Variables already set on `cmd` stay,
/// a credential too: the caller chose to pass it.
///
/// `inherited` is roko's own environment ([`process_env`]) in production;
/// tests pass their own.
pub fn apply_credential_scrub_from(
    cmd: &mut Command,
    scrub: &CredentialScrub,
    inherited: impl IntoIterator<Item = (String, OsString)>,
) {
    let explicit = explicit_env(cmd);
    let dotenv = startup_dotenv();
    let inherited: Vec<(String, OsString)> = inherited.into_iter().collect();
    let (git_config, git_lost) = scrub.git_config_env(&inherited, dotenv);
    let (stripped, kept): (Vec<_>, Vec<_>) = inherited
        .into_iter()
        .filter(|(name, _)| !is_git_config_var(name))
        .partition(|(name, value)| scrub.strips(name, value, dotenv));
    log_stripped(
        stripped
            .iter()
            .map(|(name, _)| name.as_str())
            .chain(git_lost.iter().map(String::as_str)),
    );
    cmd.env_clear();
    cmd.envs(kept);
    cmd.envs(git_config);
    restore_env(cmd, explicit);
}

/// The variables set or removed on `cmd` so far, which `env_clear` forgets.
fn explicit_env(cmd: &Command) -> Vec<(OsString, Option<OsString>)> {
    cmd.get_envs()
        .map(|(name, value)| (name.to_os_string(), value.map(OsStr::to_os_string)))
        .collect()
}

/// Set or remove again the variables [`explicit_env`] recorded.
fn restore_env(cmd: &mut Command, explicit: Vec<(OsString, Option<OsString>)>) {
    for (name, value) in explicit {
        match value {
            Some(value) => cmd.env(name, value),
            None => cmd.env_remove(name),
        };
    }
}

// ---- Agent processes -------------------------------------------------------

/// The variable that marks a process roko started for an agent: every CLI
/// agent it spawns (Claude, Codex, Gemini, Cursor, Hermes, OpenClaw) and
/// every command its own tools run for one (`bash`, `run_tests`, ACP's
/// `bash`) gets it, set to the agent's id ([`mark_agent_process`],
/// gap-31e8a7). What they start inherits it, a script an agent writes and
/// runs included, and `roko safety release` refuses to run under it: only a
/// person releases an immune control. It also tells tests and tools that a
/// process is an agent's.
pub const AGENT_ID_ENV: &str = "ROKO_AGENT_ID";

/// What [`AGENT_ID_ENV`] says on an agent process whose spawn has no agent
/// id at hand: the mark matters more than the name, so it is never left
/// off.
pub const UNNAMED_AGENT_ID: &str = "agent";

/// The value [`mark_agent_process`] gives [`AGENT_ID_ENV`] for `agent_id`:
/// the id, trimmed, or [`UNNAMED_AGENT_ID`] when it is blank or holds a NUL,
/// which no environment can carry.
#[must_use]
pub fn agent_process_id(agent_id: &str) -> &str {
    let agent_id = agent_id.trim();
    if agent_id.is_empty() || agent_id.contains('\0') {
        UNNAMED_AGENT_ID
    } else {
        agent_id
    }
}

/// Mark `cmd` as a process roko starts for agent `agent_id`: set
/// [`AGENT_ID_ENV`] to [`agent_process_id`] of it. Call it on every agent
/// spawn, and beside [`apply_gate_env`] on every command an agent runs
/// through roko's own tools; never on a check, whose commands carry their
/// own marks.
pub fn mark_agent_process(cmd: &mut Command, agent_id: &str) {
    cmd.env(AGENT_ID_ENV, agent_process_id(agent_id));
}

// ---- Check commands --------------------------------------------------------

/// GitHub tokens, which `gh` and other tools read. A check command inherits
/// one only when a passthrough list names it exactly.
pub const GITHUB_TOKEN_VARS: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// Where `gh` keeps its login (`hosts.yml`; the token itself may sit in the
/// system keychain, which `gh` reads only for a host listed there). A check
/// command gets an empty directory here ([`check_gh_config_dir`]), so `gh`
/// finds no login, unless a passthrough list names `GH_CONFIG_DIR` exactly.
pub const GH_CONFIG_DIR: &str = "GH_CONFIG_DIR";

/// The variables that tell cargo where a build keeps its output and the
/// fingerprints that decide what is fresh: `CARGO_TARGET_DIR`, and the
/// environment forms of the `build.target-dir` and `build.build-dir` config
/// values. A check command inherits one only when it names a directory inside
/// the command's own directory ([`build_dir_is_own`]), or when a passthrough
/// list names it exactly (bug-be2a53).
pub const CARGO_BUILD_DIR_VARS: &[&str] = &[
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_TARGET_DIR",
    "CARGO_BUILD_BUILD_DIR",
];

/// Why a check command does not inherit a variable of roko's environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckEnvRemoval {
    /// `[gates] strip_env` names it.
    Strip,
    /// A GitHub token, or `GH_CONFIG_DIR`.
    GithubCredential,
    /// A provider key roko loaded from a `.env` file.
    DotenvProviderKey,
    /// Another name a loaded `.env` file lists.
    Dotenv,
    /// A name that looks like a credential ([`is_secret_env_name`]).
    Credential,
    /// A value that is a URL with credentials ([`is_secret_env_value`]).
    CredentialUrl,
    /// One of [`CARGO_BUILD_DIR_VARS`] naming a directory outside the
    /// command's own: other checkouts build there too (bug-be2a53).
    SharedBuildDir,
    /// cargo-llvm-cov's rustc wrapper, which a nested cargo cannot use
    /// without the marker variables beside it ([`is_coverage_wrapper`],
    /// bug-62b77a).
    CoverageWrapper,
    /// Not on the gate allowlist ([`gate_env_allowlisted`]).
    NotAllowlisted,
}

impl CheckEnvRemoval {
    /// The class, as the run's log names it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Strip => "named in [gates] strip_env",
            Self::GithubCredential => "GitHub credentials",
            Self::DotenvProviderKey => "provider keys roko loaded from .env",
            Self::Dotenv => "other names roko loaded from .env",
            Self::Credential => "names that look like credentials",
            Self::CredentialUrl => "URLs that carry credentials",
            Self::SharedBuildDir => "cargo build dirs outside the check's directory",
            Self::CoverageWrapper => "cargo-llvm-cov's rustc wrapper",
            Self::NotAllowlisted => "not on the allowlist",
        }
    }
}

/// Why a check command does not inherit `name`, holding `value`, or `None`
/// when it does.
///
/// `strip` (`[gates] strip_env`) wins over everything. GitHub credentials
/// ([`GITHUB_TOKEN_VARS`], [`GH_CONFIG_DIR`]) and the provider keys roko
/// loaded from a `.env` file are inherited only when `passthrough` names them
/// exactly: a `PREFIX*` pattern does not admit them. Everything else follows
/// the gate policy ([`gate_env_keeps`]).
#[must_use]
pub fn check_env_removal(
    name: &str,
    value: &OsStr,
    passthrough: &[String],
    dotenv: &DotenvNames,
    strip: &[String],
) -> Option<CheckEnvRemoval> {
    if matches_any(name, strip) {
        return Some(CheckEnvRemoval::Strip);
    }
    let named = passthrough.iter().any(|pattern| pattern.trim() == name);
    let github = GITHUB_TOKEN_VARS
        .iter()
        .chain([&GH_CONFIG_DIR])
        .any(|var| var.eq_ignore_ascii_case(name));
    if github && !named {
        return Some(CheckEnvRemoval::GithubCredential);
    }
    if is_provider_key_var(name) && dotenv.supplied_value(name) && !named {
        return Some(CheckEnvRemoval::DotenvProviderKey);
    }
    if gate_env_keeps(name, value, passthrough, dotenv) {
        return None;
    }
    Some(if dotenv.is_listed(name) {
        CheckEnvRemoval::Dotenv
    } else if is_secret_env_name(name) {
        CheckEnvRemoval::Credential
    } else if is_secret_env_value(name, value) {
        CheckEnvRemoval::CredentialUrl
    } else {
        CheckEnvRemoval::NotAllowlisted
    })
}

/// The variables of `parent` a check command inherits, and the names it does
/// not, each with why ([`check_env_removal`]). cargo-llvm-cov's rustc wrapper
/// is left out too ([`is_coverage_wrapper`]).
pub fn check_env<V: AsRef<OsStr>>(
    parent: impl IntoIterator<Item = (String, V)>,
    passthrough: &[String],
    dotenv: &DotenvNames,
    strip: &[String],
) -> (Vec<(String, V)>, Vec<(String, CheckEnvRemoval)>) {
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    for (name, value) in parent {
        let removal =
            check_env_removal(&name, value.as_ref(), passthrough, dotenv, strip).or_else(|| {
                is_coverage_wrapper(&name, value.as_ref())
                    .then_some(CheckEnvRemoval::CoverageWrapper)
            });
        match removal {
            None => kept.push((name, value)),
            Some(reason) => removed.push((name, reason)),
        }
    }
    (kept, removed)
}

/// Whether `name` is one of [`CARGO_BUILD_DIR_VARS`], in any case on Windows,
/// whose environment names are case-insensitive.
fn is_cargo_build_dir_var(name: &str) -> bool {
    CARGO_BUILD_DIR_VARS.iter().any(|var| {
        if cfg!(windows) {
            var.eq_ignore_ascii_case(name)
        } else {
            *var == name
        }
    })
}

/// Whether `value`, the value of `name`, one of [`CARGO_BUILD_DIR_VARS`],
/// names a directory that belongs to the checkout a command runs in: one
/// inside `dir`, the command's directory, where no other checkout builds
/// (bug-be2a53).
///
/// Cargo names a workspace crate's build alike in every checkout of a
/// repository, and takes it as fresh whenever the checkout's sources are
/// older than it. In a build dir two checkouts share, one checkout's build
/// of a crate then stands in for the other's, and a gate passes code that
/// does not compile.
///
/// A relative value is relative to the command's directory, as cargo takes
/// it, and stays inside unless it climbs out with `..`. An absolute one is
/// compared with both paths resolved as far as they exist, symlinks
/// included. A `CARGO_BUILD_BUILD_DIR` template is the checkout's own when it
/// starts at `{workspace-root}` or holds `{workspace-path-hash}`, a hash of
/// the checkout's manifest path; any other template is not. An empty value
/// names no directory.
#[must_use]
pub fn build_dir_is_own(name: &str, value: &OsStr, dir: &Path) -> bool {
    if value.is_empty() {
        return true;
    }
    if name.eq_ignore_ascii_case("CARGO_BUILD_BUILD_DIR") {
        let Some(text) = value.to_str() else {
            return false;
        };
        if text.contains("{workspace-path-hash}") {
            return true;
        }
        if let Some(rest) = text.strip_prefix("{workspace-root}") {
            let rest = rest.trim_start_matches(['/', '\\']);
            return !rest.contains('{') && stays_inside(Path::new(rest));
        }
        if text.contains('{') {
            return false;
        }
    }
    let path = Path::new(value);
    if path.is_relative() {
        return stays_inside(path);
    }
    match (resolve_existing(dir), resolve_existing(path)) {
        (Some(dir), Some(path)) => path.starts_with(dir),
        _ => false,
    }
}

/// Whether the relative path `path` stays inside the directory it is taken
/// from: no `..`, root or prefix component.
fn stays_inside(path: &Path) -> bool {
    path.components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

/// `path` with its symlinks resolved as far as it exists: its longest
/// existing ancestor canonicalized, the rest appended. `None` when no
/// ancestor exists or the part that does not exist climbs with `..`.
fn resolve_existing(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut rest = Vec::new();
    loop {
        if let Ok(mut resolved) = std::fs::canonicalize(existing) {
            resolved.extend(rest.iter().rev());
            return Some(resolved);
        }
        rest.push(existing.file_name()?);
        existing = existing.parent()?;
    }
}

/// Move the [`CARGO_BUILD_DIR_VARS`] of `kept` that a command running in
/// `dir` does not inherit to `removed` (bug-be2a53): each one naming a
/// directory outside `dir` ([`build_dir_is_own`]), and each one when `dir` is
/// not known, unless `passthrough` names it exactly. Cargo then builds in
/// the checkout's own `target/`.
fn drop_shared_build_dirs(
    kept: &mut Vec<(String, OsString)>,
    removed: &mut Vec<(String, CheckEnvRemoval)>,
    dir: Option<&Path>,
    passthrough: &[String],
) {
    kept.retain(|(name, value)| {
        let shared = is_cargo_build_dir_var(name)
            && !passthrough.iter().any(|pattern| pattern.trim() == name)
            && !dir.is_some_and(|dir| build_dir_is_own(name, value, dir));
        if shared {
            removed.push((name.clone(), CheckEnvRemoval::SharedBuildDir));
        }
        !shared
    });
}

/// The directory `cmd` runs in, when one was set on it: absolute, taken from
/// roko's own working directory when relative.
fn command_dir(cmd: &Command) -> Option<PathBuf> {
    let dir = cmd.get_current_dir()?;
    if dir.is_absolute() {
        return Some(dir.to_path_buf());
    }
    std::env::current_dir().ok().map(|cwd| cwd.join(dir))
}

/// What `[gates]` says about every check command of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckEnvSettings {
    /// `[gates] env_passthrough`: names or `PREFIX*` patterns a check inherits
    /// beyond the allowlist, on top of the ones its caller passes.
    pub passthrough: Vec<String>,
    /// `[gates] strip_env`: names or `PREFIX*` patterns a check never
    /// inherits, even when allowlisted or passed through.
    pub strip: Vec<String>,
}

/// The check settings of the run going on, its empty `GH_CONFIG_DIR`, and
/// whether its checks' environment was logged.
struct CheckEnvState {
    settings: CheckEnvSettings,
    gh_config_dir: Option<PathBuf>,
    logged: bool,
}

static CHECK_ENV: Mutex<CheckEnvState> = Mutex::new(CheckEnvState {
    settings: CheckEnvSettings {
        passthrough: Vec::new(),
        strip: Vec::new(),
    },
    gh_config_dir: None,
    logged: false,
});

/// Start a run's checks. From now on they follow `settings`, the next one
/// logs what its environment leaves out, and they get a fresh empty
/// `GH_CONFIG_DIR`, removed when the returned guard drops at the end of the
/// run. A plan run calls this before anything runs; checks outside a run
/// follow the defaults.
#[must_use = "dropping the guard ends the run's checks"]
pub fn begin_check_run(settings: CheckEnvSettings) -> CheckRun {
    let previous = {
        let mut state = CHECK_ENV.lock();
        state.settings = settings;
        state.logged = false;
        state.gh_config_dir.take()
    };
    remove_if_empty(previous.as_deref());
    CheckRun { _run: () }
}

/// The checks of one run ([`begin_check_run`]). Dropping it removes their
/// empty `GH_CONFIG_DIR`; a check still running elsewhere then finds no
/// directory there, which `gh` reads as no login, and the next check gets a
/// new one.
#[derive(Debug)]
pub struct CheckRun {
    _run: (),
}

impl Drop for CheckRun {
    fn drop(&mut self) {
        let dir = CHECK_ENV.lock().gh_config_dir.take();
        remove_if_empty(dir.as_deref());
    }
}

/// Remove `dir` if it is an empty directory; leave anything else alone.
fn remove_if_empty(dir: Option<&Path>) {
    if let Some(dir) = dir {
        // `remove_dir` refuses a directory that holds anything.
        let _ = std::fs::remove_dir(dir);
    }
}

/// The empty directory check commands get as `GH_CONFIG_DIR`: the run's,
/// made on first use and made again when it is gone or a check left
/// something in it. It is read-only, so a check cannot log `gh` in there.
///
/// # Errors
///
/// When no new directory can be made in the temp directory.
pub fn check_gh_config_dir() -> io::Result<PathBuf> {
    let mut state = CHECK_ENV.lock();
    if let Some(dir) = &state.gh_config_dir
        && is_empty_dir(dir)
    {
        return Ok(dir.clone());
    }
    let dir = make_empty_dir()?;
    state.gh_config_dir = Some(dir.clone());
    Ok(dir)
}

/// Whether `dir` is a directory, not a link to one, with nothing in it.
fn is_empty_dir(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
        && std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

/// Make a new read-only directory in the temp directory.
fn make_empty_dir() -> io::Result<PathBuf> {
    let parent = std::env::temp_dir();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let mut taken = None;
    for attempt in 0..8 {
        let name = format!("roko-check-gh-{}-{stamp:x}-{attempt}", std::process::id());
        let dir = parent.join(name);
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new().mode(0o500).create(&dir)
        };
        #[cfg(not(unix))]
        let created = std::fs::create_dir(&dir);
        match created {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => taken = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(taken.unwrap_or_else(|| io::Error::other("every name was taken")))
}

/// Give `cmd` the environment of a check command (bug-3c4600), in place of
/// the one it would inherit:
///
/// - the variables of `inherited` that [`check_env`] keeps: the gate
///   allowlist plus `passthrough` and the run's `[gates] env_passthrough`,
///   minus `[gates] strip_env`, and minus GitHub tokens and the provider keys
///   roko loaded from a `.env` file unless a passthrough list names them
///   exactly;
/// - `GH_CONFIG_DIR` pointing at an empty directory ([`check_gh_config_dir`]),
///   so `gh` finds no login although the command keeps `HOME` and `USER`,
///   unless a passthrough list names `GH_CONFIG_DIR` exactly;
/// - none of [`CARGO_BUILD_DIR_VARS`] that names a directory outside the one
///   `cmd` runs in ([`build_dir_is_own`]), unless a passthrough list names it
///   exactly, so cargo builds in the checkout's own `target/` and no other
///   checkout's build of a crate passes for this one's (bug-be2a53). Set the
///   command's directory first: without one, each of them is left out;
/// - the variables already set on `cmd`.
///
/// `inherited` is roko's own environment ([`process_env`]) in production;
/// tests pass their own. The first check of a run logs which classes of
/// variables it left out: counts at info, names at debug, never values.
///
/// # Errors
///
/// When the empty `GH_CONFIG_DIR` cannot be made. `cmd` is then left with an
/// empty environment, and the caller must not run it: a check whose
/// environment cannot be set up does not run.
pub fn apply_check_env(
    cmd: &mut Command,
    inherited: impl IntoIterator<Item = (String, OsString)>,
    passthrough: &[String],
) -> io::Result<()> {
    let settings = CHECK_ENV.lock().settings.clone();
    let mut patterns = passthrough.to_vec();
    patterns.extend(settings.passthrough.iter().cloned());
    let own_gh_config = patterns
        .iter()
        .any(|pattern| pattern.trim() == GH_CONFIG_DIR);
    let gh_config_dir = if own_gh_config {
        None
    } else {
        match check_gh_config_dir() {
            Ok(dir) => Some(dir),
            Err(error) => {
                cmd.env_clear();
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "could not make an empty GH_CONFIG_DIR in {}: {error}",
                        std::env::temp_dir().display()
                    ),
                ));
            }
        }
    };
    let removed = apply_check_env_with(
        cmd,
        inherited,
        &patterns,
        startup_dotenv(),
        &settings.strip,
        gh_config_dir.as_deref(),
    );
    log_check_env(&removed, gh_config_dir.as_deref());
    Ok(())
}

/// [`apply_check_env`] with every input given: `gh_config_dir` is the empty
/// directory, or `None` to keep the inherited `GH_CONFIG_DIR` (a passthrough
/// list names it). Returns the names left out, each with why.
fn apply_check_env_with(
    cmd: &mut Command,
    inherited: impl IntoIterator<Item = (String, OsString)>,
    passthrough: &[String],
    dotenv: &DotenvNames,
    strip: &[String],
    gh_config_dir: Option<&Path>,
) -> Vec<(String, CheckEnvRemoval)> {
    let explicit = explicit_env(cmd);
    let (mut kept, mut removed) = check_env(inherited, passthrough, dotenv, strip);
    drop_shared_build_dirs(
        &mut kept,
        &mut removed,
        command_dir(cmd).as_deref(),
        passthrough,
    );
    cmd.env_clear();
    cmd.envs(kept);
    if let Some(dir) = gh_config_dir {
        cmd.env(GH_CONFIG_DIR, dir);
    }
    restore_env(cmd, explicit);
    removed
}

/// Log, once per run ([`begin_check_run`]), which classes of variables check
/// commands leave out and where `gh` looks for a login: counts at info, names
/// at debug, never values.
fn log_check_env(removed: &[(String, CheckEnvRemoval)], gh_config_dir: Option<&Path>) {
    {
        let mut state = CHECK_ENV.lock();
        if state.logged {
            return;
        }
        state.logged = true;
    }
    let mut classes: BTreeMap<CheckEnvRemoval, Vec<&str>> = BTreeMap::new();
    for (name, reason) in removed {
        classes.entry(*reason).or_default().push(name);
    }
    let summary = classes
        .iter()
        .map(|(reason, names)| format!("{} {}", names.len(), reason.label()))
        .collect::<Vec<_>>()
        .join(", ");
    let gh_config = gh_config_dir.map_or_else(
        || "inherited: [gates] env_passthrough names GH_CONFIG_DIR".to_string(),
        |dir| format!("an empty directory, {}", dir.display()),
    );
    tracing::info!(
        left_out = %summary,
        gh_config_dir = %gh_config,
        "check commands run without the person's credentials or a cargo build dir other \
         checkouts share; a project whose own checks need one of these variables gets it by \
         naming it exactly in [gates] env_passthrough"
    );
    for (reason, names) in &classes {
        tracing::debug!(
            class = reason.label(),
            names = %names.join(","),
            "left out of check commands"
        );
    }
}

// ---- Key files -------------------------------------------------------------

/// Files in a `.roko` directory that hold provider keys or roko credentials:
/// `.env` (`~/.roko/.env` and `<workdir>/.roko/.env`, loaded at startup),
/// `secrets.toml` (`roko config secrets`), `credentials.json`
/// (`roko login`) and `config.toml` (`~/.roko/config.toml`, the global
/// config). The global config counts whether or not it holds a secret yet:
/// it can hold `serve.auth.api_key` and provider `extra_headers`, and a check
/// of its contents could not be repeated in the Claude CLI permission rules.
pub const KEY_FILE_NAMES: &[&str] = &[".env", "secrets.toml", "credentials.json", "config.toml"];

/// The files that hold provider keys and roko credentials for home directory
/// `home` and workdir `workdir`: each of [`KEY_FILE_NAMES`] in `~/.roko` and
/// in `<workdir>/.roko`. Agents must read none of them; [`is_key_file`] is
/// the check.
#[must_use]
pub fn key_file_paths(home: Option<&Path>, workdir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for dir in home.into_iter().chain([workdir]) {
        let layout = crate::layout::RokoLayout::for_project(dir);
        paths.extend(KEY_FILE_NAMES.iter().map(|name| layout.root().join(name)));
    }
    paths
}

/// Whether agents must be kept away from `path`: it is one of
/// [`KEY_FILE_NAMES`] in a `.roko` directory, `~/.roko`, the workdir's or
/// any other checkout's.
///
/// The rest of a `.roko` directory, `~/.roko` included, stays readable. When
/// `HOME` is the workdir, as in many containers and CI jobs, `~/.roko` is
/// the workdir's `.roko`, and agents need its plans, state and the plan
/// worktrees under `.roko/worktrees`.
#[must_use]
pub fn is_key_file(path: &Path) -> bool {
    let mut components = path.components().rev();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(name)), Some(Component::Normal(dir)))
            if dir == ".roko" && name.to_str().is_some_and(|file| KEY_FILE_NAMES.contains(&file))
    )
}

/// Whether agents must be kept away from `path`, a roko config file that
/// holds a secret such as `serve.auth.api_key`.
///
/// A secret is a literal in a secret-named field, a provider header or an
/// agent variable ([`crate::config::loader::secret_fields`], through
/// [`config_text_holds_secrets`]). Besides `~/.roko/config.toml`, a key file
/// whatever it holds, roko reads its config from the project `roko.toml` (in
/// the workdir or an ancestor), from the file `ROKO_CONFIG` names, and from
/// the legacy `~/.config/roko/config.toml`. Agents may read those while they
/// hold no secret; a secret kept in `ROKO__*` variables in `.roko/.env` (for
/// example `ROKO__SERVE__AUTH__API_KEY`) leaves them readable. The loader
/// refuses such a file ([`crate::config::LoadConfigError::SecretInConfig`]),
/// so a secret sits there only if it is added while roko runs, and this check
/// covers the file tools, not a command that reads the whole project.
#[must_use]
pub fn is_config_with_secrets(path: &Path) -> bool {
    let roko_config = std::env::var_os("ROKO_CONFIG").map(PathBuf::from);
    config_holds_secrets(path, roko_config.as_deref())
}

/// [`is_config_with_secrets`], with `roko_config` the file `ROKO_CONFIG` names.
fn config_holds_secrets(path: &Path, roko_config: Option<&Path>) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    let dir = path.parent().and_then(Path::file_name);
    let is_config = name == Some("roko.toml")
        || (name == Some("config.toml") && dir.is_some_and(|dir| dir == "roko"))
        || roko_config.is_some_and(|config| same_file(config, path));
    // Only a regular file is read: opening a FIFO named roko.toml would block.
    is_config
        && std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
        && std::fs::read_to_string(path).is_ok_and(|text| config_text_holds_secrets(&text))
}

/// Whether `a` and `b` name the same file, as given or resolved.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn parent(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect()
    }

    fn kept_names(env: &[(String, String)]) -> Vec<&str> {
        env.iter().map(|(name, _)| name.as_str()).collect()
    }

    #[test]
    fn patterns_match_exact_names_and_prefixes() {
        assert!(matches_env_pattern("AWS_PROFILE", "AWS_*"));
        assert!(matches_env_pattern("DATABASE_URL", "DATABASE_URL"));
        assert!(!matches_env_pattern("DATABASE_URL_RO", "DATABASE_URL"));
        assert!(!matches_env_pattern("MY_AWS_PROFILE", "AWS_*"));
        assert!(matches_env_pattern("ANYTHING", "*"));
    }

    /// SR2-04 (bug-751680): besides key, token, secret and password words, a
    /// credential's name has a `PASS`, `PWD`, `PAT` or `DSN` word or a word
    /// ending in `PASSWORD` (`PGPASSWORD`), and `AUTH`, `COOKIE` and
    /// `PRIVATE` count unless the name ends in a word for where one is, whose
    /// it is or how it is used. The shell's `PWD` and `OLDPWD` never do.
    #[test]
    fn credential_names_are_recognised() {
        for name in [
            "OPENAI_API_KEY",
            "GITHUB_TOKEN",
            "CARGO_REGISTRY_TOKEN",
            "NPM_TOKEN",
            "npm_config__authToken",
            "ROKO_SECRET_LLM_ANTHROPIC",
            "ROKO_ATTEST_SIGNING_KEY_HEX",
            "DB_PASSWORD",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "PGPASSWORD",
            "MYSQL_PWD",
            "REDIS_PASS",
            "SMTP_PASS",
            "GITHUB_PAT",
            "SENTRY_DSN",
            "NPM_CONFIG__AUTH",
            "npm_config__auth",
            "DOCKER_AUTH_CONFIG",
            "BASIC_AUTH",
            "SESSION_COOKIE",
            "WALLET_PRIVATE",
            "CLIENTSECRET",
        ] {
            assert!(is_secret_env_name(name), "{name} should look secret");
        }
        for name in [
            "PATH",
            "PWD",
            "OLDPWD",
            "HOME",
            "CARGO_HOME",
            "ROKO_BIN",
            "ROKO_MAX_TOKENS",
            "RUST_LOG",
            "RUSTFLAGS",
            "GOPATH",
            "GOPRIVATE",
            "GOAUTH",
            "SSH_AUTH_SOCK",
            "KEYCLOAK_AUTH_URL",
            "NEXTAUTH_URL",
            "AUTH_MODE",
            "SESSION_COOKIE_NAME",
            "CARGO_REGISTRIES_PRIVATE_INDEX",
            "RAILWAY_PRIVATE_DOMAIN",
            "FLY_PRIVATE_IP",
            "CARGO_PKG_AUTHORS",
            "GIT_AUTHOR_NAME",
            "GIT_ASKPASS",
        ] {
            assert!(!is_secret_env_name(name), "{name} should not look secret");
        }
    }

    /// bug-6fe6ff: a config key holds a secret when its last word says so,
    /// and a key written as an environment variable is judged as one.
    #[test]
    fn config_keys_are_secret_by_their_last_word() {
        for key in [
            "api_key",
            "api_keys",
            "auth_token",
            "railway_api_token",
            "wallet_key",
            "token",
            "secret",
            "secrets",
            "client_secret",
            "password",
            "passphrase",
            "credentials",
            "db_pass",
            "mysql_pwd",
            "github_pat",
            "sentry_dsn",
            "pgpassword",
            "X-Api-Key",
            "extra_headers",
            "GITHUB_TOKEN",
            "ROKO_SECRET_LLM_ANTHROPIC",
        ] {
            assert!(is_secret_config_key(key), "{key} should be a secret");
        }
        for key in [
            "max_tokens",
            "max_output_tokens",
            "role_token_budgets",
            "prompt_token_budget",
            "tokenizer_ratio",
            "api_key_env",
            "key_hash",
            "rate_limit_per_key_per_sec",
            "host",
            "auth",
            "RUST_LOG",
            "X-Title",
        ] {
            assert!(!is_secret_config_key(key), "{key} should be a setting");
        }
    }

    /// SR2-04 (bug-751680): a free-form config key that holds `private_key`,
    /// `api_key` or `auth_token` anywhere is a secret's, as the substring
    /// rule had it before gap-9462b3, unless it names the variable that
    /// holds one (`*_env`).
    #[test]
    fn config_keys_with_a_credential_pair_are_secret_anywhere() {
        for key in [
            "api_key_prod",
            "private_key_hex",
            "auth_token_v2",
            "wallet_private_key_pem",
            "openai-api-key-backup",
        ] {
            assert!(is_secret_config_key(key), "{key} should be a secret");
        }
        for key in [
            "api_key_env",
            "private_key_env",
            "auth_token_env",
            "key_api_version",
            "token_auth_mode",
        ] {
            assert!(!is_secret_config_key(key), "{key} should be a setting");
        }
    }

    /// SR2-04 (bug-751680): a provider CLI or an MCP server loses the
    /// credentials the old name rule missed (`PGPASSWORD`, `MYSQL_PWD`,
    /// `GITHUB_PAT`, `SENTRY_DSN`, `NPM_CONFIG__AUTH`) and every variable
    /// whose value is a URL with credentials, and keeps a URL without them,
    /// a proxy's URL with them, and the settings around a credential.
    #[test]
    fn a_provider_cli_loses_pgpassword_and_a_url_with_a_password() {
        let mut cmd = Command::new("true");
        apply_credential_scrub_from(
            &mut cmd,
            &CredentialScrub::for_kind(ProviderKind::ClaudeCli),
            os_parent(&[
                ("PATH", "/usr/bin:/bin"),
                ("PGPASSWORD", "pg-test-not-real"),
                ("MYSQL_PWD", "mysql-test-not-real"),
                ("GITHUB_PAT", "github_pat_test_not_real"),
                ("SENTRY_DSN", "https://key-not-real@o1.ingest.sentry.io/2"),
                ("NPM_CONFIG__AUTH", "dXNlcjpwYXNz"),
                (
                    "DATABASE_URL",
                    "postgres://roko:pw-test-not-real@db.internal/roko",
                ),
                ("REDIS_URL", "redis://:pw-test-not-real@cache.internal:6379"),
                ("CACHE_URL", "redis://cache.internal:6379"),
                ("HTTPS_PROXY", "http://proxy-user:proxy-pass@proxy:3128"),
                ("KEYCLOAK_AUTH_URL", "https://auth.example.com/realms/roko"),
                ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
            ]),
        );
        assert_eq!(
            command_env(&cmd),
            vec![
                set("CACHE_URL", "redis://cache.internal:6379"),
                set("HTTPS_PROXY", "http://proxy-user:proxy-pass@proxy:3128"),
                set("KEYCLOAK_AUTH_URL", "https://auth.example.com/realms/roko"),
                set("PATH", "/usr/bin:/bin"),
                set("SSH_AUTH_SOCK", "/tmp/agent.sock"),
            ]
        );
    }

    /// SR2-04 (bug-751680): the ordinary variables of a build or a run are
    /// no credential's, by name or by value: a gate command keeps the
    /// allowlisted ones and a provider CLI all of them.
    #[test]
    fn ordinary_build_and_run_variables_survive() {
        let ordinary = [
            ("PATH", "/usr/bin:/bin"),
            ("PWD", "/work/repo"),
            ("OLDPWD", "/work"),
            ("HOME", "/home/dev"),
            ("CARGO_HOME", "/home/dev/.cargo"),
            ("CARGO_TARGET_DIR", "/work/repo/target"),
            ("CARGO_BUILD_JOBS", "4"),
            ("CARGO_TERM_COLOR", "always"),
            ("CARGO_NET_GIT_FETCH_WITH_CLI", "true"),
            (
                "CARGO_REGISTRIES_PRIVATE_INDEX",
                "sparse+https://crates.example.com/index/",
            ),
            (
                "CARGO_HTTP_PROXY",
                "http://proxy-user:proxy-pass@proxy:3128",
            ),
            ("CARGO_PKG_AUTHORS", "Roko Dev <dev@example.com>"),
            ("RUSTFLAGS", "-C link-arg=-Wl,-rpath,@loader_path"),
            ("KEYCLOAK_AUTH_URL", "https://auth.example.com/realms/roko"),
            ("GIT_AUTHOR_NAME", "Roko Dev"),
            ("GIT_COMMITTER_EMAIL", "dev@example.com"),
            ("GIT_DIR", "/work/repo/.git"),
            ("GIT_SSH_COMMAND", "ssh -o BatchMode=yes"),
            ("GIT_ASKPASS", "/usr/bin/true"),
            ("GIT_TERMINAL_PROMPT", "0"),
        ];
        let none = DotenvNames::new();
        for (name, value) in ordinary {
            assert!(!is_secret_env_name(name), "{name} looks like a credential");
            assert!(
                !is_secret_env_value(name, OsStr::new(value)),
                "{name}={value} holds a credential"
            );
            assert!(
                !CredentialScrub::default().strips(name, value, &none),
                "a provider CLI loses {name}"
            );
        }
        assert_eq!(
            kept_names(&gate_env(parent(&ordinary), &[], &none)),
            vec![
                "PATH",
                "HOME",
                "CARGO_HOME",
                "CARGO_TARGET_DIR",
                "CARGO_BUILD_JOBS",
                "CARGO_TERM_COLOR",
                "CARGO_NET_GIT_FETCH_WITH_CLI",
                "CARGO_REGISTRIES_PRIVATE_INDEX",
                "CARGO_HTTP_PROXY",
                "CARGO_PKG_AUTHORS",
                "RUSTFLAGS",
            ]
        );
    }

    /// SR2-04 (bug-751680): a check loses an allowlisted variable whose value
    /// is a URL with credentials, and says why, unless a passthrough list
    /// names it; a proxy keeps its credentials.
    #[test]
    fn a_check_loses_a_url_with_credentials_unless_passed_through() {
        let parent = parent(&[
            ("PATH", "/bin"),
            ("GOPROXY", "https://go-user:go-pass@goproxy.example.com"),
            (
                "npm_config_registry",
                "https://npm-user:npm-pass@npm.example.com/",
            ),
            ("npm_config_cache", "/tmp/npm"),
            ("HTTPS_PROXY", "http://proxy-user:proxy-pass@proxy:3128"),
        ]);
        let none = DotenvNames::new();
        let (kept, removed) = check_env(parent.clone(), &[], &none, &[]);
        assert_eq!(
            kept_names(&kept),
            vec!["PATH", "npm_config_cache", "HTTPS_PROXY"]
        );
        assert_eq!(
            removals(&removed),
            vec![
                ("GOPROXY", CheckEnvRemoval::CredentialUrl),
                ("npm_config_registry", CheckEnvRemoval::CredentialUrl),
            ]
        );
        let (kept, _) = check_env(parent, &patterns(&["GOPROXY"]), &none, &[]);
        assert_eq!(
            kept_names(&kept),
            vec!["PATH", "GOPROXY", "npm_config_cache", "HTTPS_PROXY"]
        );
    }

    #[test]
    fn gate_env_keeps_allowlist_and_drops_everything_else() {
        let env = gate_env(
            parent(&[
                ("PATH", "/usr/bin"),
                ("HOME", "/home/dev"),
                ("LANG", "en_US.UTF-8"),
                ("LC_ALL", "C"),
                ("CARGO_HOME", "/home/dev/.cargo"),
                ("CARGO_TARGET_DIR", "/tmp/target"),
                ("RUSTC_WRAPPER", "sccache"),
                ("RUST_BACKTRACE", "1"),
                ("GOPATH", "/go"),
                ("npm_config_cache", "/tmp/npm"),
                ("ROKO_BIN", "/repo/target/debug/roko"),
                ("https_proxy", "http://proxy:3128"),
                ("OPENAI_API_KEY", "sk-test-not-real"),
                ("ANTHROPIC_API_KEY", "sk-ant-test-not-real"),
                ("GITHUB_TOKEN", "ghp_test"),
                ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
                ("AWS_SECRET_ACCESS_KEY", "aws-test"),
                ("GOOGLE_CLOUD_PROJECT", "proj"),
                ("RANDOM_APP_SETTING", "x"),
            ]),
            &[],
            &DotenvNames::new(),
        );
        assert_eq!(
            kept_names(&env),
            vec![
                "PATH",
                "HOME",
                "LANG",
                "LC_ALL",
                "CARGO_HOME",
                "CARGO_TARGET_DIR",
                "RUSTC_WRAPPER",
                "RUST_BACKTRACE",
                "GOPATH",
                "npm_config_cache",
                "ROKO_BIN",
                "https_proxy",
            ]
        );
    }

    /// bug-62b77a: `cargo llvm-cov` runs the tests with its own executable as
    /// `RUSTC_WRAPPER`, and its marker variables beside it, which no policy
    /// here passes on. Without them, it takes a nested cargo's rustc call for a
    /// `cargo llvm-cov` command and refuses it. Gate and check commands leave
    /// out a rustc wrapper variable that names cargo-llvm-cov, however its
    /// path is written. A person's own wrapper, sccache, stays.
    #[test]
    fn cargo_llvm_covs_wrapper_stays_out_of_gate_and_check_commands() {
        for wrapper in [
            "/home/runner/.cargo/bin/cargo-llvm-cov",
            "cargo-llvm-cov",
            r"C:\Users\ci\.cargo\bin\cargo-llvm-cov.exe",
        ] {
            let env = parent(&[
                ("PATH", "/usr/bin"),
                ("RUSTC_WRAPPER", wrapper),
                ("RUSTC_WORKSPACE_WRAPPER", wrapper),
                ("__CARGO_LLVM_COV_RUSTC_WRAPPER", "1"),
                ("CARGO_LLVM_COV", "1"),
            ]);
            let gate = gate_env(env.clone(), &[], &DotenvNames::new());
            assert_eq!(
                kept_names(&gate),
                vec!["PATH", "CARGO_LLVM_COV"],
                "{wrapper}"
            );
            let (kept, removed) = check_env(env, &[], &DotenvNames::new(), &[]);
            assert_eq!(
                kept_names(&kept),
                vec!["PATH", "CARGO_LLVM_COV"],
                "{wrapper}"
            );
            assert_eq!(
                removals(&removed),
                vec![
                    ("RUSTC_WRAPPER", CheckEnvRemoval::CoverageWrapper),
                    ("RUSTC_WORKSPACE_WRAPPER", CheckEnvRemoval::CoverageWrapper),
                    (
                        "__CARGO_LLVM_COV_RUSTC_WRAPPER",
                        CheckEnvRemoval::NotAllowlisted
                    ),
                ],
                "{wrapper}"
            );
        }
        let env = parent(&[
            ("RUSTC_WRAPPER", "sccache"),
            ("RUSTC_WORKSPACE_WRAPPER", "/opt/homebrew/bin/sccache"),
        ]);
        let gate = gate_env(env.clone(), &[], &DotenvNames::new());
        assert_eq!(
            kept_names(&gate),
            vec!["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"]
        );
        let (kept, removed) = check_env(env, &[], &DotenvNames::new(), &[]);
        assert_eq!(
            kept_names(&kept),
            vec!["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"]
        );
        assert!(removed.is_empty(), "{removed:?}");
    }

    #[test]
    fn gate_env_drops_secret_looking_names_even_under_allowed_prefixes() {
        let env = gate_env(
            parent(&[
                ("CARGO_REGISTRY_TOKEN", "cio-test"),
                ("NPM_TOKEN", "npm-test"),
                ("ROKO_API_KEY", "roko-test"),
                ("ROKO_SERVER_AUTH_TOKEN", "serve-test"),
                ("ROKO_SECRET_LLM_ANTHROPIC", "sk-ant-test"),
                ("ROKO_LOG", "debug"),
            ]),
            &[],
            &DotenvNames::new(),
        );
        assert_eq!(kept_names(&env), vec!["ROKO_LOG"]);
    }

    #[test]
    fn gate_env_treats_dotenv_names_as_secrets() {
        let mut dotenv = DotenvNames::new();
        dotenv.insert("ROKO_LOG", true);
        dotenv.insert("RUST_LOG", false);
        let env = gate_env(
            parent(&[
                ("ROKO_LOG", "debug"),
                ("RUST_LOG", "info"),
                ("PATH", "/bin"),
            ]),
            &[],
            &dotenv,
        );
        assert_eq!(kept_names(&env), vec!["PATH"]);
    }

    #[test]
    fn gate_passthrough_admits_names_and_prefixes_even_when_secret() {
        let mut dotenv = DotenvNames::new();
        dotenv.insert("DATABASE_URL", true);
        let env = gate_env(
            parent(&[
                ("DATABASE_URL", "postgres://localhost/test"),
                ("AWS_PROFILE", "dev"),
                ("AWS_SECRET_ACCESS_KEY", "aws-test"),
                ("OPENAI_API_KEY", "sk-test-not-real"),
            ]),
            &patterns(&["DATABASE_URL", "AWS_*"]),
            &dotenv,
        );
        assert_eq!(
            kept_names(&env),
            vec!["DATABASE_URL", "AWS_PROFILE", "AWS_SECRET_ACCESS_KEY"]
        );
    }

    #[test]
    fn gate_env_passes_os_string_values_through() {
        let env = gate_env(
            vec![("PATH".to_string(), std::ffi::OsString::from("/bin"))],
            &[],
            &DotenvNames::new(),
        );
        assert_eq!(env.len(), 1);
    }

    #[test]
    fn provider_keys_include_the_catalog() {
        assert!(is_provider_key_var("OPENAI_API_KEY"));
        assert!(is_provider_key_var("NVIDIA_API_KEY"));
        assert!(!is_provider_key_var("GITHUB_TOKEN"));
        assert!(!is_provider_key_var("PATH"));
    }

    #[test]
    fn scrub_strips_other_providers_keys_from_a_cli() {
        let scrub = CredentialScrub::for_kind(ProviderKind::ClaudeCli);
        let stripped: Vec<&str> = [
            "PATH",
            "HOME",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
            "GITHUB_TOKEN",
            "ROKO_SERVE_AUTH_API_KEY",
            "ROKO_LOG",
        ]
        .into_iter()
        .filter(|name| scrub.strips(name, "value-not-real", &DotenvNames::new()))
        .collect();
        assert_eq!(
            stripped,
            vec![
                "OPENAI_API_KEY",
                "GEMINI_API_KEY",
                "GITHUB_TOKEN",
                "ROKO_SERVE_AUTH_API_KEY"
            ]
        );
    }

    #[test]
    fn credential_scrub_strips_unknown_secret_names() {
        let scrub = CredentialScrub::for_kind(ProviderKind::ClaudeCli);
        let dotenv = DotenvNames::new();
        let strips = |scrub: &CredentialScrub, name: &str| scrub.strips(name, "x", &dotenv);
        // Exported secrets whose names roko does not know as provider keys.
        for name in [
            "AWS_SECRET_ACCESS_KEY",
            "GITHUB_TOKEN",
            "GH_TOKEN",
            "STRIPE_SECRET_KEY",
        ] {
            assert!(strips(&scrub, name), "{name} should be stripped");
        }
        for name in ["PATH", "HOME"] {
            assert!(!strips(&scrub, name), "{name} should be kept");
        }
        // Claude's own key, exported in the shell roko started from.
        assert!(!strips(&scrub, "ANTHROPIC_API_KEY"));
        // A CLI that reads a cloud credential itself gets it through a keep
        // pattern (`[agent] env_passthrough = ["AWS_*"]`).
        let scrub = scrub.keep("AWS_*");
        assert!(!strips(&scrub, "AWS_SECRET_ACCESS_KEY"));
        assert!(strips(&scrub, "GITHUB_TOKEN"));
    }

    #[test]
    fn scrub_keeps_a_cli_credential_from_the_users_shell() {
        let scrub = CredentialScrub::for_kind(ProviderKind::ClaudeCli);
        let key = "sk-ant-not-real";
        // Exported in the shell roko started from: `claude` would see it anyway.
        assert!(!scrub.strips("ANTHROPIC_API_KEY", key, &DotenvNames::new()));
        // Also listed in `~/.roko/.env`, but the shell value won.
        let mut dotenv = DotenvNames::new();
        dotenv.insert("ANTHROPIC_API_KEY", false);
        assert!(!scrub.strips("ANTHROPIC_API_KEY", key, &dotenv));
    }

    #[test]
    fn scrub_strips_a_cli_credential_only_roko_loaded() {
        let mut dotenv = DotenvNames::new();
        dotenv.insert("ANTHROPIC_API_KEY", true);
        let key = "sk-ant-not-real";
        let scrub = CredentialScrub::for_kind(ProviderKind::ClaudeCli);
        assert!(scrub.strips("ANTHROPIC_API_KEY", key, &dotenv));
        // Naming it as the provider's `api_key_env` opts back in.
        let scrub = scrub.keep("ANTHROPIC_API_KEY");
        assert!(!scrub.strips("ANTHROPIC_API_KEY", key, &dotenv));
    }

    #[test]
    fn scrub_strips_every_dotenv_name_unless_kept() {
        let mut dotenv = DotenvNames::new();
        dotenv.insert("AWS_PROFILE", true);
        dotenv.insert("CUSTOM_SETTING", true);
        let scrub = CredentialScrub::for_kind(ProviderKind::CodexCli);
        assert!(scrub.strips("AWS_PROFILE", "dev", &dotenv));
        assert!(scrub.strips("CUSTOM_SETTING", "on", &dotenv));
        let scrub = scrub.keep_all(["AWS_*"]);
        assert!(!scrub.strips("AWS_PROFILE", "dev", &dotenv));
        assert!(scrub.strips("CUSTOM_SETTING", "on", &dotenv));
    }

    #[test]
    fn generic_scrub_has_no_own_credentials() {
        let scrub = CredentialScrub::default();
        let none = DotenvNames::new();
        assert!(scrub.strips("ANTHROPIC_API_KEY", "sk-ant-not-real", &none));
        assert!(scrub.strips("OPENAI_API_KEY", "sk-not-real", &none));
        assert!(!scrub.strips("PATH", "/usr/bin", &none));
    }

    fn os_parent(items: &[(&str, &str)]) -> Vec<(String, OsString)> {
        items
            .iter()
            .map(|(name, value)| ((*name).to_string(), OsString::from(*value)))
            .collect()
    }

    /// RUN-07: one rule gives cargo's environment in roko's children. A check
    /// runs at the gate job cap, and with the cap off gets nothing; an agent's
    /// own cargo runs at most `AGENT_CARGO_JOBS` jobs, without incremental
    /// builds; neither ever gets a `RUSTC_WRAPPER` from roko; and a value the
    /// command already has wins.
    #[test]
    fn cargo_children_take_their_job_counts_from_one_rule() {
        let limits = |cargo_jobs| GateLimits {
            cargo_jobs,
            nice: 0,
        };
        let pair = |name: &'static str, value: &str| (name, value.to_string());
        assert_eq!(
            cargo_child_env(&limits(Some(6)), CargoChild::Check),
            [
                pair("CARGO_BUILD_JOBS", "6"),
                pair("RUST_TEST_THREADS", "6")
            ]
        );
        assert!(cargo_child_env(&limits(None), CargoChild::Check).is_empty());
        assert_eq!(
            cargo_child_env(&limits(Some(6)), CargoChild::Agent),
            [
                pair("CARGO_BUILD_JOBS", "2"),
                pair("CARGO_INCREMENTAL", "0")
            ]
        );
        assert_eq!(
            cargo_child_env(&limits(Some(1)), CargoChild::Agent)[0],
            pair("CARGO_BUILD_JOBS", "1")
        );
        assert_eq!(
            cargo_child_env(&limits(None), CargoChild::Agent)[0],
            pair("CARGO_BUILD_JOBS", "2")
        );
        for child in [CargoChild::Check, CargoChild::Agent] {
            for cap in [Some(6), Some(1), None] {
                assert!(
                    cargo_child_env(&limits(cap), child)
                        .iter()
                        .all(|(name, _)| !name.starts_with("RUSTC")),
                    "{child:?} at {cap:?}"
                );
            }
        }

        let mut cmd = Command::new("true");
        cmd.env("CARGO_BUILD_JOBS", "8");
        apply_cargo_child_policy(&mut cmd, &limits(Some(6)), CargoChild::Agent);
        assert_eq!(
            command_env(&cmd),
            [
                ("CARGO_BUILD_JOBS".to_string(), Some("8".to_string())),
                ("CARGO_INCREMENTAL".to_string(), Some("0".to_string())),
            ]
        );
    }

    fn command_env(cmd: &Command) -> Vec<(String, Option<String>)> {
        let mut env: Vec<_> = cmd
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        env.sort();
        env
    }

    fn set(name: &str, value: &str) -> (String, Option<String>) {
        (name.to_string(), Some(value.to_string()))
    }

    #[test]
    fn gate_env_on_a_command_replaces_the_inherited_env() {
        let mut cmd = Command::new("true");
        cmd.env("CARGO_BUILD_JOBS", "2");
        apply_gate_env(
            &mut cmd,
            os_parent(&[
                ("PATH", "/usr/bin:/bin"),
                ("CARGO_HOME", "/home/dev/.cargo"),
                ("OPENAI_API_KEY", "sk-test-not-real"),
                ("MY_SECRET_TOKEN", "tok-test-not-real"),
                ("DATABASE_URL", "postgres://db"),
            ]),
            &patterns(&["DATABASE_URL"]),
        );
        assert_eq!(
            command_env(&cmd),
            vec![
                set("CARGO_BUILD_JOBS", "2"),
                set("CARGO_HOME", "/home/dev/.cargo"),
                set("DATABASE_URL", "postgres://db"),
                set("PATH", "/usr/bin:/bin"),
            ]
        );
    }

    #[test]
    fn credential_scrub_on_a_command_keeps_other_variables_and_explicit_ones() {
        let mut cmd = Command::new("true");
        cmd.env("MCP_SERVER_SETTING", "from-config");
        cmd.env("PERPLEXITY_API_KEY", "named-in-the-config");
        apply_credential_scrub_from(
            &mut cmd,
            &CredentialScrub::default(),
            os_parent(&[
                ("PATH", "/usr/bin:/bin"),
                ("GITHUB_TOKEN", "ghp_test"),
                ("OPENAI_API_KEY", "sk-test-not-real"),
                ("ANTHROPIC_API_KEY", "sk-ant-test-not-real"),
                ("ROKO_SERVE_AUTH_API_KEY", "serve-test-not-real"),
                ("PERPLEXITY_API_KEY", "pplx-inherited"),
            ]),
        );
        // Provider keys, roko's own credentials and a shell `GITHUB_TOKEN`
        // go, other variables stay, and a value set on the command wins.
        assert_eq!(
            command_env(&cmd),
            vec![
                set("MCP_SERVER_SETTING", "from-config"),
                set("PATH", "/usr/bin:/bin"),
                set("PERPLEXITY_API_KEY", "named-in-the-config"),
            ]
        );
    }

    /// bug-adf799: git reads `GIT_CONFIG_COUNT` config entries from the
    /// environment, entry `i` a `GIT_CONFIG_KEY_<i>` and a
    /// `GIT_CONFIG_VALUE_<i>`, and refuses to run while one it counts is
    /// missing. A provider CLI or an MCP server gets them whole: here it
    /// loses the entry that carries an authorization header and keeps the
    /// other two, numbered again with their count, and git, run in the
    /// child's environment, reads them.
    #[test]
    fn git_environment_config_stays_whole_in_a_child() {
        let path = std::env::var("PATH").unwrap_or_default();
        let home = std::env::temp_dir().display().to_string();
        // git runs outside any repository, so it reads no repository's own
        // config: a CI checkout keeps an `http.<url>.extraheader` there.
        let outside = tempfile::tempdir().expect("tempdir");
        let ceiling = outside.path().display().to_string();
        let mut git = Command::new("git");
        git.current_dir(outside.path())
            .args(["config", "--get-regexp", r"^(safe|http|roko)\."]);
        apply_credential_scrub_from(
            &mut git,
            &CredentialScrub::for_kind(ProviderKind::ClaudeCli),
            os_parent(&[
                ("PATH", path.as_str()),
                ("HOME", home.as_str()),
                ("GIT_CEILING_DIRECTORIES", ceiling.as_str()),
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_GLOBAL", "/dev/null"),
                ("GIT_CONFIG_COUNT", "3"),
                ("GIT_CONFIG_KEY_0", "safe.directory"),
                ("GIT_CONFIG_VALUE_0", "*"),
                (
                    "GIT_CONFIG_KEY_1",
                    "http.https://git.example.test/.extraheader",
                ),
                (
                    "GIT_CONFIG_VALUE_1",
                    "AUTHORIZATION: basic eC1hY2Nlc3MtdG9rZW46bm90LXJlYWw=",
                ),
                ("GIT_CONFIG_KEY_2", "roko.adf799"),
                ("GIT_CONFIG_VALUE_2", "kept"),
            ]),
        );

        let output = git.output().expect("run git");
        assert!(
            output.status.success(),
            "git refused the child's environment: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "safe.directory *\nroko.adf799 kept\n"
        );
        let entries: Vec<_> = command_env(&git)
            .into_iter()
            .filter(|(name, _)| {
                ["GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"]
                    .iter()
                    .any(|part| name.starts_with(part))
            })
            .collect();
        assert_eq!(
            entries,
            vec![
                set("GIT_CONFIG_COUNT", "2"),
                set("GIT_CONFIG_KEY_0", "safe.directory"),
                set("GIT_CONFIG_KEY_1", "roko.adf799"),
                set("GIT_CONFIG_VALUE_0", "*"),
                set("GIT_CONFIG_VALUE_1", "kept"),
            ]
        );
    }

    /// bug-adf799: a child gets what git would read of its environment
    /// config and no more, less the entries that carry a credential: none of
    /// it when there is no count, the count is no number, an entry it counts
    /// is missing, or every entry carries one (a URL with credentials in the
    /// key, as an `insteadOf` rewrite has it, or a token in the value), and
    /// never an entry past the count. `GIT_CONFIG_KEY_<i>`'s `KEY` is git's
    /// word for the config key it names, not a credential's.
    #[test]
    fn a_child_gets_git_s_environment_config_as_git_reads_it() {
        let child = |parent: &[(&str, &str)]| {
            let mut cmd = Command::new("true");
            apply_credential_scrub_from(&mut cmd, &CredentialScrub::default(), os_parent(parent));
            command_env(&cmd)
        };
        let safe = [
            ("GIT_CONFIG_KEY_0", "safe.directory"),
            ("GIT_CONFIG_VALUE_0", "*"),
        ];
        let none: Vec<(String, Option<String>)> = Vec::new();
        assert_eq!(child(&safe), none, "no count");
        assert_eq!(
            child(&[&[("GIT_CONFIG_COUNT", "one")][..], &safe[..]].concat()),
            none,
            "no number"
        );
        assert_eq!(
            child(&[&[("GIT_CONFIG_COUNT", "2")][..], &safe[..]].concat()),
            none,
            "an entry missing"
        );
        for (key, value) in [
            (
                "url.https://x-access-token:ghs_notreal@github.com/.insteadof",
                "https://github.com/",
            ),
            (
                "credential.helper",
                "!echo password=ghp_notarealtokenbutlongenough",
            ),
            ("http.extraheader", "X-Api-Key: not-a-real-key"),
        ] {
            assert_eq!(
                child(&[
                    ("GIT_CONFIG_COUNT", "1"),
                    ("GIT_CONFIG_KEY_0", key),
                    ("GIT_CONFIG_VALUE_0", value),
                ]),
                none,
                "{key} = {value}"
            );
        }
        assert_eq!(
            child(
                &[
                    &[("GIT_CONFIG_COUNT", "1")][..],
                    &safe[..],
                    &[
                        ("GIT_CONFIG_KEY_1", "user.name"),
                        ("GIT_CONFIG_VALUE_1", "x")
                    ],
                ]
                .concat()
            ),
            vec![
                set("GIT_CONFIG_COUNT", "1"),
                set("GIT_CONFIG_KEY_0", "safe.directory"),
                set("GIT_CONFIG_VALUE_0", "*"),
            ],
            "an entry past the count"
        );
        for name in ["GIT_CONFIG_KEY_0", "GIT_CONFIG_KEY_12", "GIT_CONFIG_COUNT"] {
            assert!(!is_secret_env_name(name), "{name}");
        }
    }

    /// gap-31e8a7: an agent's process carries `ROKO_AGENT_ID`, set to its
    /// id, over one it inherited; a spawn with no id at hand still marks it.
    /// The gate policy keeps the mark on what the process starts, and the
    /// credential scrub never takes it.
    #[test]
    fn an_agent_process_is_marked_with_its_id() {
        let marked = |agent_id: &str| {
            let mut cmd = Command::new("true");
            apply_gate_env(
                &mut cmd,
                os_parent(&[("PATH", "/usr/bin:/bin"), (AGENT_ID_ENV, "outer")]),
                &[],
            );
            mark_agent_process(&mut cmd, agent_id);
            command_env(&cmd)
        };

        // `command_env` sorts by name.
        assert_eq!(
            marked("live-a/glm"),
            vec![
                set("PATH", "/usr/bin:/bin"),
                set(AGENT_ID_ENV, "live-a/glm")
            ]
        );
        for unnamed in ["", "  ", "bad\0id"] {
            assert_eq!(
                marked(unnamed),
                vec![
                    set("PATH", "/usr/bin:/bin"),
                    set(AGENT_ID_ENV, UNNAMED_AGENT_ID)
                ],
                "{unnamed:?}"
            );
        }
        let id = OsStr::new("live-a/glm");
        assert!(gate_env_keeps(AGENT_ID_ENV, id, &[], &DotenvNames::new()));
        assert!(!CredentialScrub::default().strips(AGENT_ID_ENV, id, &DotenvNames::new()));
    }

    #[test]
    fn key_files_cover_both_roko_dirs() {
        let home = Path::new("/home/dev");
        let workdir = Path::new("/work/repo");
        let paths = key_file_paths(Some(home), workdir);
        for expected in [
            "/home/dev/.roko/.env",
            "/home/dev/.roko/credentials.json",
            "/work/repo/.roko/.env",
            "/work/repo/.roko/secrets.toml",
        ] {
            assert!(
                paths.contains(&PathBuf::from(expected)),
                "{expected} missing from {paths:?}"
            );
        }
        for path in &paths {
            assert!(is_key_file(path), "{}", path.display());
        }
        assert_eq!(key_file_paths(None, workdir).len(), KEY_FILE_NAMES.len());

        // The key files in any other checkout's .roko, and relative paths.
        for path in ["/elsewhere/repo/.roko/.env", ".roko/secrets.toml"] {
            assert!(is_key_file(Path::new(path)), "{path}");
        }
        // The global config, which can hold serve.auth.api_key.
        assert!(is_key_file(Path::new("/home/dev/.roko/config.toml")));
        // The rest of a .roko directory, ~/.roko's too, and look-alikes.
        for path in [
            "/work/repo/.roko/state/graph/p/checkpoint.json",
            "/home/dev/.roko/logs/daemon.log",
            "/work/repo/.roko/config/config.toml",
            "/work/repo/.env",
            "/work/repo/.roko-old/.env",
            "/work/repo/.roko/.env/nested",
            "/home/dev/.rokorc",
        ] {
            assert!(!is_key_file(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn key_file_policy_when_home_is_workdir() {
        // Containers and CI jobs often run with HOME set to the project, so
        // ~/.roko and the workdir's .roko are one directory. Its key files
        // are refused; its plans, state and plan worktrees are not.
        let workdir = Path::new("/app");
        let paths = key_file_paths(Some(workdir), workdir);
        assert_eq!(paths.len(), 2 * KEY_FILE_NAMES.len());
        for name in KEY_FILE_NAMES {
            let path = workdir.join(".roko").join(name);
            assert!(paths.contains(&path), "{} missing", path.display());
            assert!(is_key_file(&path), "{}", path.display());
        }
        for path in [
            "/app/.roko",
            "/app/.roko/state/graph/p/checkpoint.json",
            "/app/.roko/prd/drafts/x.md",
            "/app/.roko/worktrees/p-t1/src/lib.rs",
            "/app/.roko/worktrees/p-t1/config.toml",
        ] {
            assert!(!is_key_file(Path::new(path)), "{path}");
        }
        // A plan worktree's own .roko is still covered.
        assert!(is_key_file(Path::new(
            "/app/.roko/worktrees/p-t1/.roko/.env"
        )));
    }

    #[test]
    fn no_agent_readable_config_file_holds_the_serve_api_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |path: &Path, text: &str| std::fs::write(path, text).expect("write config");
        let serve_key = "[serve.auth]\nenabled = true\napi_key = \"sk-serve-test\"\n";

        // Every file roko reads its config from is off limits while it
        // holds the key: the project roko.toml, the file ROKO_CONFIG names,
        // the legacy ~/.config/roko/config.toml, and ~/.roko/config.toml,
        // a key file whatever it holds.
        let project = dir.path().join("roko.toml");
        write(&project, serve_key);
        assert!(config_holds_secrets(&project, None));
        let named = dir.path().join("deploy.toml");
        write(&named, serve_key);
        assert!(!config_holds_secrets(&named, None), "not a config file");
        assert!(config_holds_secrets(&named, Some(named.as_path())));
        let legacy = dir.path().join("roko").join("config.toml");
        std::fs::create_dir_all(dir.path().join("roko")).expect("mkdir");
        write(&legacy, serve_key);
        assert!(config_holds_secrets(&legacy, None));
        assert!(is_key_file(&dir.path().join(".roko").join("config.toml")));

        // The other credentials a config can hold, and one that won't parse.
        for text in [
            "[server]\nauth_token = \"t\"\n",
            "[deploy]\nrailway_api_token = \"t\"\n",
            "[webhooks.github]\nsecret = \"s\"\n",
            "[chain]\nwallet_key = \"0xabc\"\n",
            "[platforms.chat]\nkind = \"discord\"\ntoken = \"literal\"\n",
            "[providers.x.extra_headers]\nX-Org = \"org-1\"\n",
            "[agent]\nenv = [[\"OPENAI_API_KEY\", \"sk-x\"]]\n",
            "[serve.auth\napi_key = \"sk-serve-test\"\n",
        ] {
            write(&project, text);
            assert!(config_holds_secrets(&project, None), "{text}");
        }
        // Without a secret, agents keep reading the project config.
        for text in [
            "[serve.auth]\nenabled = true\napi_key = \"\"\n",
            "[providers.x]\napi_key_env = \"X_API_KEY\"\n",
            "[platforms.chat]\nkind = \"discord\"\ntoken = { env = \"DISCORD_TOKEN\" }\n",
            "[agent]\nmax_tokens_per_turn = 4096\n",
            "[providers.x.extra_headers]\nAuthorization = \"Bearer ${X_API_KEY}\"\n",
            "[providers.x.extra_headers]\ntoken_file = \"/run/secrets/x\"\n",
            "[agent]\nenv = [[\"RUST_LOG\", \"debug\"]]\n",
            "",
        ] {
            write(&project, text);
            assert!(!config_holds_secrets(&project, None), "{text}");
        }
    }

    #[test]
    fn harness_scrub_keeps_shell_keys_and_strips_dotenv_keys() {
        let mut dotenv = DotenvNames::new();
        dotenv.insert("OPENROUTER_API_KEY", true);
        let scrub = CredentialScrub::for_kind(ProviderKind::Hermes);
        assert!(!scrub.strips("OPENAI_API_KEY", "sk-not-real", &dotenv));
        assert!(scrub.strips("OPENROUTER_API_KEY", "sk-or-not-real", &dotenv));
    }

    /// Tests that use the run's check state ([`begin_check_run`]) take this
    /// lock, so that one's run does not remove another's directory.
    static CHECK_STATE: Mutex<()> = Mutex::new(());

    fn removals(removed: &[(String, CheckEnvRemoval)]) -> Vec<(&str, CheckEnvRemoval)> {
        removed
            .iter()
            .map(|(name, reason)| (name.as_str(), *reason))
            .collect()
    }

    /// bug-3c4600: a check keeps `HOME` and `USER`, but no GitHub token, and
    /// no `GH_CONFIG_DIR` of its own, unless a passthrough list names one
    /// exactly: a pattern does not.
    #[test]
    fn check_env_drops_github_credentials_unless_named_exactly() {
        let parent = parent(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/dev"),
            ("USER", "dev"),
            ("GH_TOKEN", "gho_test"),
            ("GITHUB_TOKEN", "ghp_test"),
            ("GH_ENTERPRISE_TOKEN", "ghe_test"),
            ("GITHUB_ENTERPRISE_TOKEN", "ghe_test"),
            ("GH_CONFIG_DIR", "/home/dev/.config/gh"),
        ]);
        let wide = patterns(&["GH_*", "GITHUB_*", "*"]);
        let (kept, removed) = check_env(parent.clone(), &wide, &DotenvNames::new(), &[]);
        assert_eq!(kept_names(&kept), vec!["PATH", "HOME", "USER"]);
        assert_eq!(
            removals(&removed),
            [
                "GH_TOKEN",
                "GITHUB_TOKEN",
                "GH_ENTERPRISE_TOKEN",
                "GITHUB_ENTERPRISE_TOKEN",
                "GH_CONFIG_DIR",
            ]
            .map(|name| (name, CheckEnvRemoval::GithubCredential))
        );

        let named = patterns(&["GH_TOKEN", "GH_CONFIG_DIR"]);
        let (kept, _) = check_env(parent, &named, &DotenvNames::new(), &[]);
        assert_eq!(
            kept_names(&kept),
            vec!["PATH", "HOME", "USER", "GH_TOKEN", "GH_CONFIG_DIR"]
        );
    }

    /// The provider keys roko loaded from a `.env` file reach a check only by
    /// exact name; a key the person exported keeps the gate policy's rule.
    #[test]
    fn check_env_drops_provider_keys_roko_loaded_unless_named_exactly() {
        let mut dotenv = DotenvNames::new();
        dotenv.insert("OPENAI_API_KEY", true);
        dotenv.insert("CEREBRAS_API_KEY", true);
        dotenv.insert("DATABASE_URL", true);
        let parent = parent(&[
            ("OPENAI_API_KEY", "sk-test-not-real"),
            ("CEREBRAS_API_KEY", "csk-test-not-real"),
            ("DATABASE_URL", "postgres://db"),
            ("ANTHROPIC_API_KEY", "sk-ant-exported-not-real"),
            ("PATH", "/bin"),
        ]);

        let (kept, removed) = check_env(parent.clone(), &[], &dotenv, &[]);
        assert_eq!(kept_names(&kept), vec!["PATH"]);
        assert_eq!(
            removals(&removed),
            vec![
                ("OPENAI_API_KEY", CheckEnvRemoval::DotenvProviderKey),
                ("CEREBRAS_API_KEY", CheckEnvRemoval::DotenvProviderKey),
                ("DATABASE_URL", CheckEnvRemoval::Dotenv),
                ("ANTHROPIC_API_KEY", CheckEnvRemoval::Credential),
            ]
        );

        // A pattern admits other `.env` names and exported keys, as the gate
        // policy does, but not a provider key roko loaded.
        let wide = patterns(&["*"]);
        let (kept, _) = check_env(parent.clone(), &wide, &dotenv, &[]);
        assert_eq!(
            kept_names(&kept),
            vec!["DATABASE_URL", "ANTHROPIC_API_KEY", "PATH"]
        );
        let named = patterns(&["OPENAI_API_KEY"]);
        let (kept, _) = check_env(parent, &named, &dotenv, &[]);
        assert_eq!(kept_names(&kept), vec!["OPENAI_API_KEY", "PATH"]);
    }

    /// `[gates] strip_env` removes allowlisted and passed-through names alike.
    #[test]
    fn strip_env_wins_over_the_allowlist_and_passthrough() {
        let parent = parent(&[
            ("PATH", "/bin"),
            ("RUSTC_WRAPPER", "sccache"),
            ("CARGO_REGISTRIES_CORP_INDEX", "https://corp/index"),
            ("CARGO_HOME", "/home/dev/.cargo"),
            ("DATABASE_URL", "postgres://db"),
        ]);
        let (kept, removed) = check_env(
            parent,
            &patterns(&["DATABASE_URL"]),
            &DotenvNames::new(),
            &patterns(&["RUSTC_WRAPPER", "CARGO_REGISTRIES_*", "DATABASE_URL"]),
        );
        assert_eq!(kept_names(&kept), vec!["PATH", "CARGO_HOME"]);
        assert_eq!(
            removals(&removed),
            vec![
                ("RUSTC_WRAPPER", CheckEnvRemoval::Strip),
                ("CARGO_REGISTRIES_CORP_INDEX", CheckEnvRemoval::Strip),
                ("DATABASE_URL", CheckEnvRemoval::Strip),
            ]
        );
    }

    /// On a command: `GH_CONFIG_DIR` points at the empty directory, no token
    /// or `.env`-loaded key is left, a passed-through name is, and so are the
    /// variables the caller set.
    #[test]
    fn check_env_on_a_command() {
        let mut dotenv = DotenvNames::new();
        dotenv.insert("OPENAI_API_KEY", true);
        let empty = tempfile::tempdir().expect("tempdir");
        let mut cmd = Command::new("true");
        cmd.env("CARGO_TARGET_DIR", "/tmp/target");
        let removed = apply_check_env_with(
            &mut cmd,
            os_parent(&[
                ("PATH", "/usr/bin:/bin"),
                ("HOME", "/home/dev"),
                ("GH_TOKEN", "gho_test"),
                ("GITHUB_TOKEN", "ghp_test"),
                ("GH_CONFIG_DIR", "/home/dev/.config/gh"),
                ("OPENAI_API_KEY", "sk-test-not-real"),
                ("DATABASE_URL", "postgres://db"),
            ]),
            &patterns(&["DATABASE_URL"]),
            &dotenv,
            &[],
            Some(empty.path()),
        );
        assert_eq!(
            command_env(&cmd),
            vec![
                set("CARGO_TARGET_DIR", "/tmp/target"),
                set("DATABASE_URL", "postgres://db"),
                set("GH_CONFIG_DIR", &empty.path().to_string_lossy()),
                set("HOME", "/home/dev"),
                set("PATH", "/usr/bin:/bin"),
            ]
        );
        assert_eq!(removed.len(), 4, "{removed:?}");

        // A passthrough list that names GH_CONFIG_DIR keeps the person's.
        let mut cmd = Command::new("true");
        apply_check_env_with(
            &mut cmd,
            os_parent(&[("GH_CONFIG_DIR", "/home/dev/.config/gh")]),
            &patterns(&["GH_CONFIG_DIR"]),
            &DotenvNames::new(),
            &[],
            None,
        );
        assert_eq!(
            command_env(&cmd),
            vec![set("GH_CONFIG_DIR", "/home/dev/.config/gh")]
        );
    }

    /// bug-be2a53: a cargo build dir is a check's own when it lies inside the
    /// check's directory; not when it lies outside, climbs out of it, leads
    /// out through a symlink, or is a template no checkout owns.
    #[test]
    fn a_build_dir_is_the_checks_own_only_inside_its_directory() {
        let repo = tempfile::tempdir().expect("tempdir");
        let checkout = repo.path().join(".roko").join("worktrees").join("a");
        std::fs::create_dir_all(&checkout).expect("checkout");
        let own = |name: &str, value: &Path| build_dir_is_own(name, value.as_os_str(), &checkout);
        let target = "CARGO_TARGET_DIR";
        assert!(
            !own(target, &repo.path().join("target")),
            "the main checkout's target dir"
        );
        assert!(
            own(target, &checkout.join("target")),
            "its own, not built yet"
        );
        assert!(own(target, Path::new("target")));
        assert!(own(target, Path::new("./build/target")));
        assert!(!own(target, Path::new("../target")));
        assert!(!own(target, Path::new("out/../../target")));
        assert!(!own(target, &checkout.join("..").join("b").join("target")));
        assert!(
            own(target, Path::new("")),
            "an empty value names no directory"
        );
        #[cfg(unix)]
        {
            let shared = repo.path().join("shared");
            std::fs::create_dir(&shared).expect("shared dir");
            std::os::unix::fs::symlink(&shared, checkout.join("link")).expect("a link out");
            assert!(!own(target, &checkout.join("link").join("target")));
            let alias = repo.path().join("alias");
            std::os::unix::fs::symlink(&checkout, &alias).expect("a link to the checkout");
            assert!(
                own(target, &alias.join("target")),
                "the checkout by another path"
            );
        }
        let build = "CARGO_BUILD_BUILD_DIR";
        assert!(own(build, Path::new("{workspace-root}/target/build")));
        assert!(own(
            build,
            Path::new("{cargo-cache-home}/build/{workspace-path-hash}")
        ));
        assert!(!own(build, Path::new("{cargo-cache-home}/build")));
        assert!(!own(build, Path::new("{workspace-root}/../build")));
        assert!(!own(build, &repo.path().join("build")));
    }

    /// bug-be2a53: on a command, a check keeps the cargo build dirs inside
    /// its directory and loses the rest, and all of them when its directory
    /// is not set yet. An exact passthrough name keeps one wherever it
    /// points, a pattern does not, and one the caller sets stays.
    #[test]
    fn check_env_keeps_only_the_build_dirs_of_the_checks_directory() {
        let repo = tempfile::tempdir().expect("tempdir");
        let checkout = repo.path().join("checkout");
        std::fs::create_dir(&checkout).expect("checkout");
        let shared = repo.path().join("target");
        let shared = shared.to_str().expect("a UTF-8 path");
        let inherited = || {
            os_parent(&[
                ("PATH", "/bin"),
                ("CARGO_TARGET_DIR", shared),
                ("CARGO_BUILD_TARGET_DIR", "target"),
                ("CARGO_BUILD_BUILD_DIR", "{cargo-cache-home}/build"),
            ])
        };
        let none = DotenvNames::new();

        let mut cmd = Command::new("true");
        cmd.current_dir(&checkout);
        let removed = apply_check_env_with(&mut cmd, inherited(), &[], &none, &[], None);
        assert_eq!(
            command_env(&cmd),
            vec![set("CARGO_BUILD_TARGET_DIR", "target"), set("PATH", "/bin")]
        );
        assert_eq!(
            removals(&removed),
            vec![
                ("CARGO_TARGET_DIR", CheckEnvRemoval::SharedBuildDir),
                ("CARGO_BUILD_BUILD_DIR", CheckEnvRemoval::SharedBuildDir),
            ]
        );

        let mut unplaced = Command::new("true");
        apply_check_env_with(&mut unplaced, inherited(), &[], &none, &[], None);
        assert_eq!(command_env(&unplaced), vec![set("PATH", "/bin")]);

        let mut cmd = Command::new("true");
        cmd.current_dir(&checkout)
            .env("CARGO_BUILD_BUILD_DIR", "/own/build");
        let named = patterns(&["CARGO_TARGET_DIR", "CARGO_*"]);
        apply_check_env_with(&mut cmd, inherited(), &named, &none, &[], None);
        assert_eq!(
            command_env(&cmd),
            vec![
                set("CARGO_BUILD_BUILD_DIR", "/own/build"),
                set("CARGO_BUILD_TARGET_DIR", "target"),
                set("CARGO_TARGET_DIR", shared),
                set("PATH", "/bin"),
            ]
        );
    }

    /// The directory is empty and read-only; one a check wrote into, or one
    /// that is gone, is replaced; a run's directory goes with the run.
    #[test]
    fn checks_get_an_empty_gh_config_dir_per_run() {
        let _state = CHECK_STATE.lock();
        let run = begin_check_run(CheckEnvSettings::default());
        let dir = check_gh_config_dir().expect("an empty directory");
        assert!(is_empty_dir(&dir), "{}", dir.display());
        assert_eq!(check_gh_config_dir().expect("the same directory"), dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dir)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o222, 0, "writable: {mode:o}");
            // A check that makes it writable and logs in there.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        }
        std::fs::write(dir.join("hosts.yml"), "github.com:\n").expect("a login");
        let fresh = check_gh_config_dir().expect("a new directory");
        assert_ne!(fresh, dir);
        assert!(is_empty_dir(&fresh));
        std::fs::remove_dir_all(&dir).expect("clean up the written one");

        drop(run);
        assert!(!fresh.exists(), "the run's directory stays after the run");
        let next = begin_check_run(CheckEnvSettings::default());
        let after = check_gh_config_dir().expect("a directory for the next run");
        assert!(is_empty_dir(&after));
        drop(next);
        assert!(!after.exists());
    }

    /// The first check of a run logs what it left out; later ones do not,
    /// until the next run begins.
    #[test]
    fn a_run_logs_its_check_environment_once() {
        let _state = CHECK_STATE.lock();
        let run = begin_check_run(CheckEnvSettings {
            passthrough: patterns(&["DATABASE_URL"]),
            strip: patterns(&["RUSTC_WRAPPER"]),
        });
        let mut cmd = Command::new("true");
        apply_check_env(
            &mut cmd,
            os_parent(&[
                ("PATH", "/bin"),
                ("DATABASE_URL", "postgres://db"),
                ("RUSTC_WRAPPER", "sccache"),
                ("GITHUB_TOKEN", "ghp_test"),
            ]),
            &[],
        )
        .expect("the check environment");
        // The run's settings apply without the caller passing them.
        let env = command_env(&cmd);
        let names: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["DATABASE_URL", "GH_CONFIG_DIR", "PATH"]);
        assert!(CHECK_ENV.lock().logged, "the first check logs");
        drop(run);
        let next = begin_check_run(CheckEnvSettings::default());
        assert!(!CHECK_ENV.lock().logged, "a new run logs again");
        drop(next);
    }

    /// Where [`a_check_without_its_environment_does_not_run`] tells its child
    /// test process to look.
    const FAIL_CLOSED_CHILD: &str = "ROKO_CHECK_ENV_FAIL_CLOSED_CHILD";

    /// A check whose empty `GH_CONFIG_DIR` cannot be made gets an error and
    /// an empty environment: it must not run. The temp directory is set for
    /// a child test process, away from other tests.
    #[test]
    fn a_check_without_its_environment_does_not_run() {
        let missing = tempfile::tempdir().expect("tempdir").path().join("gone");
        let output = Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "child_env::tests::check_env_fail_closed_child",
                "--nocapture",
            ])
            .env(FAIL_CLOSED_CHILD, "1")
            .env("TMPDIR", &missing)
            .env("TMP", &missing)
            .env("TEMP", &missing)
            .output()
            .expect("run the child test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(
            stdout.contains("1 passed"),
            "the child test did not run: {stdout}"
        );
    }

    /// Run by [`a_check_without_its_environment_does_not_run`] only.
    #[test]
    fn check_env_fail_closed_child() {
        if std::env::var_os(FAIL_CLOSED_CHILD).is_none() {
            return;
        }
        let mut cmd = Command::new("true");
        cmd.env("CARGO_TARGET_DIR", "/tmp/target");
        let error = apply_check_env(&mut cmd, os_parent(&[("PATH", "/bin")]), &[])
            .expect_err("no temp directory, no check environment");
        assert!(error.to_string().contains("GH_CONFIG_DIR"), "{error}");
        assert_eq!(command_env(&cmd), Vec::new(), "the environment was cleared");
    }
}
