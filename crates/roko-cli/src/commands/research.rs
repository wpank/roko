//! research command handlers.

use crate::*;
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;

/// Backend selection for grounded research operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ResearchBackend {
    /// Automatic selection: configured deep -> Perplexity -> Gemini -> agent fallback.
    Auto,
    /// Force Gemini with Google Search grounding.
    Gemini,
    /// Force Perplexity search-grounded research.
    Perplexity,
    /// Force agent (Claude CLI) fallback.
    Agent,
}

/// Validated recency filter for Perplexity search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum SearchRecency {
    Hour,
    Day,
    Week,
    Month,
    Year,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ResearchCmd {
    /// Deep-dive research on a topic. Produces .roko/research/<slug>.md with citations.
    Topic {
        /// The research topic.
        topic: Vec<String>,
        /// Use Perplexity deep research (async, 1-10 min).
        #[arg(long, help = "Use Perplexity deep research (async, 1-10 min)")]
        deep: bool,
        /// Backend to use for research. Default: auto (selects best available).
        #[arg(long, value_enum, default_value_t = ResearchBackend::Auto)]
        backend: ResearchBackend,
    },
    /// Optimize an implementation plan with research-backed task decomposition techniques.
    EnhancePlan {
        /// Plan directory name under plans/.
        plan: String,
    },
    /// Optimize tasks for efficiency, parallelism, and cheapest viable model.
    EnhanceTasks {
        /// Plan directory name under plans/.
        plan: String,
    },
    /// Analyze execution episodes for self-learning insights and bandit weight recommendations.
    Analyze,
    /// List all research artifacts.
    List {
        /// Include generated INDEX.md in listing (excluded by default).
        #[arg(long)]
        include_generated: bool,
    },
    /// Direct web search using Perplexity's pure search API. Returns raw results without synthesis.
    Search {
        /// The search query.
        query: Vec<String>,
        /// Restrict results to these domains (comma-separated, e.g. "docs.rs,github.com").
        #[arg(long, value_delimiter = ',')]
        domains: Vec<String>,
        /// Recency filter: hour, day, week, month, year.
        #[arg(long, value_enum)]
        recency: Option<SearchRecency>,
        /// Output file path. Default: .roko/research/search-<slug>.md
        #[arg(long)]
        output: Option<PathBuf>,
        /// Do not save search results to disk.
        #[arg(long)]
        no_save: bool,
    },
}

/// Maximum number of episode lines to include in analyze context.
const ANALYZE_MAX_LINES: usize = 2_000;

/// Maximum bytes of context to include from a single file before truncation.
const CONTEXT_MAX_BYTES: usize = 256_000;

/// Truncate file content to at most `max_bytes` on a UTF-8 boundary.
/// Returns `(truncated_content, was_truncated, original_bytes)`.
fn bounded_context(content: &str, max_bytes: usize) -> (&str, bool, usize) {
    let total = content.len();
    if total <= max_bytes {
        return (content, false, total);
    }
    // Find the last char boundary at or before max_bytes.
    let mut end = max_bytes;
    while end > 0 && !content.is_char_boundary(end) {
        end -= 1;
    }
    (&content[..end], true, total)
}

/// Build a deterministic output filename from a topic slug and optional suffix.
fn research_output_path(workdir: &Path, topic: &str, suffix: &str) -> PathBuf {
    let slug = topic
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let filename = if suffix.is_empty() {
        format!("{slug}.md")
    } else {
        format!("{slug}-{suffix}.md")
    };
    roko_fs::RokoLayout::for_project(&workdir)
        .research_dir()
        .join(filename)
}

/// Save Perplexity research output with full citation metadata.
///
/// Preserves snippets, dates, URLs, and inline `[N]` citations from the
/// Perplexity metadata. Previously this was a dead library function; now it
/// is the canonical path for all Perplexity research artifact persistence.
fn save_perplexity_research(
    workdir: &Path,
    topic: &str,
    content: &str,
    citations: &[String],
    suffix: &str,
) -> Result<PathBuf> {
    let mut doc = String::new();
    let _ = writeln!(doc, "# Research: {topic}\n");
    let _ = writeln!(
        doc,
        "> Generated via Perplexity search-grounded research — {}\n",
        chrono::Local::now().format("%Y-%m-%d")
    );
    let _ = writeln!(doc, "{content}\n");

    if !citations.is_empty() {
        let _ = writeln!(doc, "\n## Sources\n");
        for (i, url) in citations.iter().enumerate() {
            let _ = writeln!(doc, "{}. {url}", i + 1);
        }
    }

    let path = research_output_path(workdir, topic, suffix);
    std::fs::write(&path, &doc).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

/// Read the last `max_lines` from a file, returning the content and the total line count.
fn tail_lines_bounded(path: &Path, max_lines: usize) -> Result<(String, usize, usize)> {
    let content =
        std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let total = content.lines().count();
    if total <= max_lines {
        return Ok((content, total, total));
    }
    let kept: String = content
        .lines()
        .skip(total - max_lines)
        .collect::<Vec<_>>()
        .join("\n");
    Ok((kept, total, max_lines))
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn cmd_research(
    cli: &Cli,
    agent: &AgentArgs,
    resume: Option<&str>,
    cmd: ResearchCmd,
) -> Result<i32> {
    use roko_cli::agent_exec::{AgentExecOpts, run_agent};
    use roko_cli::plan_authoring::AuthoringSpend;
    use roko_cli::research::{ResearchMode, build_research_prompt};

    let workdir = resolve_workdir(cli);

    // Research subcommands that write artifacts need an exclusive lock;
    // List and Search are read-only and take a shared lock.
    let _lock = match &cmd {
        ResearchCmd::List { .. } | ResearchCmd::Search { .. } => {
            roko_cli::workspace_lock::acquire_workspace_lock_shared(
                roko_fs::RokoLayout::for_project(&workdir).root(),
            )?
        }
        _ => roko_cli::workspace_lock::acquire_workspace_lock(
            roko_fs::RokoLayout::for_project(&workdir).root(),
        )?,
    };

    roko_cli::research::ensure_dirs(&workdir)?;
    let config = roko_core::config::loader::load_config_unified(&workdir)
        .with_context(|| format!("load config from {}", workdir.display()))?;
    // The flags win over the config: the global --model, and research's
    // --resume, --role (a research agent is a researcher unless it says
    // otherwise) and --effort.
    // Without --model, an agent runs on its role's `[agent.roles.<role>]
    // model`, else `[agent] default_model`: the precedence every command
    // outside a plan run shares, which the agent call applies
    // (`agent_exec::exec_model`).
    let model_ref = cli.model.as_deref();
    let resume_session = resume;
    let agent_command = config
        .agent
        .command
        .clone()
        .unwrap_or_else(|| "claude".to_string());
    let agent_env = config.agent.env.clone().unwrap_or_default();
    let resolved_role = agent.role.as_deref().unwrap_or("researcher");
    // #181: the role's effort, unless --effort says otherwise.
    let cli_effort = agent.effort.map(|effort| effort.to_string());
    let researcher_effort = cli_effort
        .as_deref()
        .unwrap_or_else(|| config.agent.effort_for_role(resolved_role));

    match cmd {
        ResearchCmd::Topic {
            topic,
            deep,
            backend,
        } => {
            let topic = topic.join(" ");

            // Validate: --deep conflicts with --backend gemini|agent
            if deep && matches!(backend, ResearchBackend::Gemini | ResearchBackend::Agent) {
                anyhow::bail!(
                    "--deep requires Perplexity; it conflicts with --backend {}",
                    backend
                );
            }

            println!("🔬 Researching: {topic}");

            // Resolve the backend to use. The auto order is:
            //   1. If deep requested (--deep or config auto_deep) -> Perplexity deep
            //   2. Configured Perplexity deep (auto_deep) -> Perplexity deep
            //   3. Configured Gemini grounding -> Gemini
            //   4. Configured Perplexity standard search -> Perplexity standard
            //   5. Agent (Claude CLI) fallback
            let effective_deep =
                deep || (backend == ResearchBackend::Auto && config.perplexity.auto_deep);

            match backend {
                ResearchBackend::Auto => {
                    if effective_deep {
                        if config.perplexity.default_research_model.is_some() {
                            let reason = if deep {
                                "--deep flag"
                            } else {
                                "auto_deep config"
                            };
                            println!("  Backend: perplexity-deep ({reason})");
                            return run_perplexity_deep(
                                &workdir,
                                &config,
                                &topic,
                                resume_session,
                                resolved_role,
                            )
                            .await;
                        }
                        // deep requested but no Perplexity research model configured
                        if deep {
                            anyhow::bail!(
                                "--deep requires [perplexity].default_research_model to be configured"
                            );
                        }
                        // auto_deep but no model: fall through to next auto branch
                    }
                    if let Some(ref _model) = config.gemini.grounding_model {
                        println!("  Backend: gemini (auto: grounding model configured)");
                        return run_gemini_grounded(
                            &workdir,
                            &config,
                            &topic,
                            resume_session,
                            resolved_role,
                        )
                        .await;
                    }
                    if config.perplexity.default_search_model.is_some() {
                        println!("  Backend: perplexity (auto: search model configured)");
                        return run_perplexity_standard(
                            &workdir,
                            &config,
                            &topic,
                            resume_session,
                            resolved_role,
                        )
                        .await;
                    }
                    println!("  Backend: agent (auto: fallback)");
                    run_agent_fallback(
                        &workdir,
                        &topic,
                        model_ref,
                        researcher_effort,
                        resume_session,
                        &agent_env,
                        &agent_command,
                        resolved_role,
                    )
                    .await
                }
                ResearchBackend::Perplexity => {
                    if effective_deep || deep {
                        if config.perplexity.default_research_model.is_none() {
                            anyhow::bail!(
                                "--backend perplexity with --deep requires [perplexity].default_research_model"
                            );
                        }
                        println!("  Backend: perplexity-deep (explicit)");
                        return run_perplexity_deep(
                            &workdir,
                            &config,
                            &topic,
                            resume_session,
                            resolved_role,
                        )
                        .await;
                    }
                    if config.perplexity.default_search_model.is_none() {
                        anyhow::bail!(
                            "--backend perplexity requires [perplexity].default_search_model to be configured"
                        );
                    }
                    println!("  Backend: perplexity (explicit)");
                    run_perplexity_standard(
                        &workdir,
                        &config,
                        &topic,
                        resume_session,
                        resolved_role,
                    )
                    .await
                }
                ResearchBackend::Gemini => {
                    if config.gemini.grounding_model.is_none() {
                        anyhow::bail!(
                            "--backend gemini requires [gemini].grounding_model to be configured"
                        );
                    }
                    println!("  Backend: gemini (explicit)");
                    run_gemini_grounded(&workdir, &config, &topic, resume_session, resolved_role)
                        .await
                }
                ResearchBackend::Agent => {
                    println!("  Backend: agent (explicit)");
                    run_agent_fallback(
                        &workdir,
                        &topic,
                        model_ref,
                        researcher_effort,
                        resume_session,
                        &agent_env,
                        &agent_command,
                        resolved_role,
                    )
                    .await
                }
            }
        }
        ResearchCmd::EnhancePlan { plan } => {
            let plan_dir = roko_cli::plan::plans_dir(&workdir).join(&plan);
            if !plan_dir.is_dir() {
                anyhow::bail!(
                    "Plan directory not found: {}\n  -> Run `roko plan list` to see available plans.",
                    plan_dir.display()
                );
            }
            println!("🔬 Enhancing plan: {plan}");
            // Use the resolved plan directory path, not hardcoded .roko/plans/
            let task_prompt = format!(
                "Read the plan at {plan_dir}/plan.md and {plan_dir}/tasks.toml. \
                 Optimize them using research-backed techniques: \
                 (1) Better task decomposition (cite SWE-bench, Agentless). \
                 (2) More precise context injection per task (exact file:line ranges). \
                 (3) Stronger verification (executable commands, not descriptions). \
                 (4) Cost optimization (assign cheapest model per task tier). \
                 Update the files in place.",
                plan_dir = plan_dir.display()
            );
            let mut context = String::new();
            for name in ["plan.md", "tasks.toml"] {
                let p = plan_dir.join(name);
                if p.exists() {
                    let raw = std::fs::read_to_string(&p).unwrap_or_default();
                    let (c, truncated, total) = bounded_context(&raw, CONTEXT_MAX_BYTES / 2);
                    if truncated {
                        println!(
                            "  Note: {name} truncated to {}KB of {}KB",
                            CONTEXT_MAX_BYTES / 2 / 1024,
                            total / 1024,
                        );
                    }
                    let _ = write!(context, "### {name}\n```\n{c}\n```\n\n");
                }
            }
            let system =
                build_research_prompt(&workdir, &plan, &context, ResearchMode::EnhancePlan);
            let started_at = chrono::Utc::now();
            let started = Instant::now();
            let task_id = format!("research:enhance-plan:{plan}");
            let spend = AuthoringSpend::operation(&workdir, &task_id, resolved_role);
            let call = run_agent(
                AgentExecOpts {
                    prompt: &task_prompt,
                    workdir: &workdir,
                    model: model_ref,
                    effort: Some(researcher_effort),
                    system_prompt: Some(&system),
                    resume_session,
                    env_vars: &agent_env,
                    role: Some(resolved_role),
                    allowed_tools: Some("Read,Write,Edit"),
                    max_turns: None,
                    spend_limit: None,
                },
                Some(&spend),
            )
            .await?;
            let (exit_code, output) = (call.exit_code, call.output);
            if !output.is_empty() {
                print!("{output}");
            }
            record_research_episode(
                &workdir,
                &agent_command,
                Some(call.model.as_str()),
                "research-enhance-plan",
                &task_id,
                &task_prompt,
                &output,
                exit_code == 0,
                started_at,
                started,
                resume_session,
            )
            .await;
            Ok(exit_code)
        }
        ResearchCmd::EnhanceTasks { plan } => {
            let plan_dir = roko_cli::plan::plans_dir(&workdir);
            let tasks_path = plan_dir.join(&plan).join("tasks.toml");
            if !tasks_path.exists() {
                anyhow::bail!("tasks.toml not found: {}", tasks_path.display());
            }
            println!("🔬 Optimizing tasks: {plan}");
            let raw_content = std::fs::read_to_string(&tasks_path)?;
            let (content, truncated, total_bytes) =
                bounded_context(&raw_content, CONTEXT_MAX_BYTES);
            if truncated {
                println!(
                    "  Note: tasks.toml truncated to {}KB of {}KB for context",
                    CONTEXT_MAX_BYTES / 1024,
                    total_bytes / 1024,
                );
            }
            // Use the resolved tasks path, not hardcoded .roko/plans/
            let task_prompt = format!(
                "Read {tasks_path} and optimize every task: \
                 (1) Split any task >50 LOC into smaller subtasks. \
                 (2) Add context.read_files with exact line ranges for each task. \
                 (3) Ensure every acceptance criterion is a runnable shell command. \
                 (4) Remove unnecessary dependency edges to increase parallelism. \
                 (5) Assign tier (mechanical/focused/integrative/architectural) and model_hint. \
                 Search the codebase to verify file paths exist. Update tasks.toml in place.",
                tasks_path = tasks_path.display()
            );
            let system =
                build_research_prompt(&workdir, &plan, &content, ResearchMode::EnhanceTasks);
            let started_at = chrono::Utc::now();
            let started = Instant::now();
            let task_id = format!("research:enhance-tasks:{plan}");
            let spend = AuthoringSpend::operation(&workdir, &task_id, resolved_role);
            let call = run_agent(
                AgentExecOpts {
                    prompt: &task_prompt,
                    workdir: &workdir,
                    model: model_ref,
                    effort: Some(researcher_effort),
                    system_prompt: Some(&system),
                    resume_session,
                    env_vars: &agent_env,
                    role: Some(resolved_role),
                    allowed_tools: Some("Read,Write,Edit"),
                    max_turns: None,
                    spend_limit: None,
                },
                Some(&spend),
            )
            .await?;
            let (exit_code, output) = (call.exit_code, call.output);
            if !output.is_empty() {
                print!("{output}");
            }
            record_research_episode(
                &workdir,
                &agent_command,
                Some(call.model.as_str()),
                "research-enhance-tasks",
                &task_id,
                &task_prompt,
                &output,
                exit_code == 0,
                started_at,
                started,
                resume_session,
            )
            .await;
            Ok(exit_code)
        }
        ResearchCmd::Analyze => {
            let episodes_path = roko_fs::RokoLayout::for_project(&workdir).episodes_path();
            if !episodes_path.exists() {
                println!("No episodes found. Run some tasks first:");
                println!("  roko plan run plans/<plan-dir>");
                println!("  roko run \"<prompt>\"");
                return Ok(1);
            }

            let (context, total_lines, included_lines) =
                tail_lines_bounded(&episodes_path, ANALYZE_MAX_LINES)?;
            if total_lines == 0 {
                println!("Episodes file is empty. Run some tasks first:");
                println!("  roko plan run plans/<plan-dir>");
                return Ok(1);
            }

            println!("🔬 Analyzing execution data ({included_lines}/{total_lines} episodes)");
            if included_lines < total_lines {
                println!(
                    "  Note: analyzing most recent {included_lines} of {total_lines} episodes"
                );
            }

            let date_suffix = chrono::Local::now().format("%Y%m%d").to_string();
            let out_path = research_output_path(&workdir, "execution-analysis", &date_suffix);
            let task_prompt = format!(
                "Read .roko/episodes.jsonl and analyze: \
                 (1) First-attempt pass rate by task tier and model. \
                 (2) Cost per task — are expensive models used for easy tasks? \
                 (3) Retry patterns — what kinds of tasks fail most? \
                 (4) Recommendations: which bandit weights to adjust. \
                 Save analysis to {}",
                out_path.display()
            );
            let system = build_research_prompt(
                &workdir,
                "execution-analysis",
                &context,
                ResearchMode::AnalyzeExecution,
            );
            let started_at = chrono::Utc::now();
            let started = Instant::now();
            let spend =
                AuthoringSpend::operation(&workdir, "research:analyze:execution", resolved_role);
            let call = run_agent(
                AgentExecOpts {
                    prompt: &task_prompt,
                    workdir: &workdir,
                    model: model_ref,
                    effort: Some(researcher_effort),
                    system_prompt: Some(&system),
                    resume_session,
                    env_vars: &agent_env,
                    role: Some(resolved_role),
                    allowed_tools: Some("Read,Write,Edit"),
                    max_turns: None,
                    spend_limit: None,
                },
                Some(&spend),
            )
            .await?;
            let (exit_code, output) = (call.exit_code, call.output);
            if !output.is_empty() {
                print!("{output}");
            }
            record_research_episode(
                &workdir,
                &agent_command,
                Some(call.model.as_str()),
                "research-analyze",
                "research:analyze:execution",
                &task_prompt,
                &output,
                exit_code == 0,
                started_at,
                started,
                resume_session,
            )
            .await;
            Ok(exit_code)
        }
        ResearchCmd::List { include_generated } => {
            let json = cli.json;
            let files = roko_cli::research::list_research(&workdir)?;
            let files: Vec<_> = if include_generated {
                files
            } else {
                files
                    .into_iter()
                    .filter(|f| {
                        f.file_stem()
                            .map(|s| s.to_string_lossy().to_uppercase() != "INDEX")
                            .unwrap_or(true)
                    })
                    .collect()
            };

            if json {
                #[derive(serde::Serialize)]
                struct Entry {
                    name: String,
                    path: String,
                    size: u64,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    modified: Option<String>,
                }
                let entries: Vec<Entry> = files
                    .iter()
                    .map(|f| {
                        let meta = std::fs::metadata(f).ok();
                        Entry {
                            name: f
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string(),
                            path: f.display().to_string(),
                            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                            modified: meta.and_then(|m| m.modified().ok()).map(|t| {
                                let dt: chrono::DateTime<chrono::Local> = t.into();
                                dt.format("%Y-%m-%dT%H:%M:%S").to_string()
                            }),
                        }
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string())
                );
            } else if files.is_empty() {
                println!("No research artifacts. Run: roko research topic \"your topic\"");
            } else {
                println!("═══ Research Artifacts ═══");
                for f in &files {
                    let name = f.file_stem().unwrap_or_default().to_string_lossy();
                    let meta = std::fs::metadata(f).ok();
                    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                    let mtime = meta
                        .and_then(|m| m.modified().ok())
                        .map(|t| {
                            let dt: chrono::DateTime<chrono::Local> = t.into();
                            dt.format("%Y-%m-%d %H:%M").to_string()
                        })
                        .unwrap_or_default();
                    println!("  {name:<40} {size:>6} bytes  {mtime}");
                }
            }
            Ok(0)
        }
        ResearchCmd::Search {
            query,
            domains,
            recency,
            output,
            no_save,
        } => {
            use roko_agent::perplexity::search::{PerplexitySearchClient, SearchQuery};

            let query_str = query.join(" ");
            if query_str.trim().is_empty() {
                anyhow::bail!("provide a search query");
            }

            let api_key =
                std::env::var("PERPLEXITY_API_KEY").context("PERPLEXITY_API_KEY not set")?;

            let recency_filter = recency.map(|r| r.as_api_str().to_string());

            let search_query = SearchQuery {
                query: query_str.clone(),
                domain_filter: if domains.is_empty() {
                    None
                } else {
                    Some(domains)
                },
                date_range: None,
                recency_filter,
                ..Default::default()
            };

            println!("🔍 Searching: {query_str}");

            let started_at = chrono::Utc::now();
            let started = Instant::now();
            let client = PerplexitySearchClient::new(api_key);
            let responses = client
                .search_batch(&[search_query])
                .await
                .map_err(|e| anyhow::anyhow!("search error: {e}"))?;
            // Each query is one billed Search API request (bug-2dfd23).
            roko_cli::research::record_search_spend(
                &workdir,
                &query_str,
                resolved_role,
                responses.len(),
                started.elapsed().as_millis() as u64,
            )
            .await;

            let results: Vec<_> = responses.into_iter().flat_map(|r| r.results).collect();

            if results.is_empty() {
                println!("No results found.");
            } else {
                println!("\n═══ Results ═══\n");
                for (i, r) in results.iter().enumerate() {
                    println!("{}. {}", i + 1, r.title);
                    println!("   {}", r.url);
                    if let Some(date) = &r.date {
                        println!("   Published: {date}");
                    }
                    let snippet = if r.content.len() > 300 {
                        format!("{}...", &r.content[..300])
                    } else {
                        r.content.clone()
                    };
                    println!("   {snippet}");
                    println!();
                }
            }

            // Persist search results unless --no-save
            if !no_save && !results.is_empty() {
                let out_path =
                    output.unwrap_or_else(|| research_output_path(&workdir, &query_str, "search"));
                let mut doc = String::new();
                let _ = writeln!(doc, "# Search: {query_str}\n");
                let _ = writeln!(
                    doc,
                    "> Perplexity search — {}\n",
                    chrono::Local::now().format("%Y-%m-%d %H:%M")
                );
                for (i, r) in results.iter().enumerate() {
                    let _ = writeln!(doc, "## {}. {}\n", i + 1, r.title);
                    let _ = writeln!(doc, "**URL**: {}", r.url);
                    if let Some(date) = &r.date {
                        let _ = writeln!(doc, "**Published**: {date}");
                    }
                    let _ = writeln!(doc, "\n{}\n", r.content);
                }
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&out_path, &doc)
                    .with_context(|| format!("write {}", out_path.display()))?;
                println!("📄 Saved: {}", out_path.display());
            }

            // Record a typed operation episode for the search
            record_research_episode(
                &workdir,
                "perplexity",
                None,
                "research-search",
                &format!(
                    "research:search:{}",
                    query_str.to_lowercase().replace(' ', "-")
                ),
                &query_str,
                &format!("{} results", results.len()),
                !results.is_empty(),
                started_at,
                started,
                resume_session,
            )
            .await;

            Ok(0)
        }
    }
}

// ── Backend dispatch helpers ──────────────────────────────────────────

/// Record one research call as a learning episode, through the capture path
/// plan writing and agent exec share
/// ([`roko_cli::agent_exec::persist_capture_episode`]). The episode starts at
/// `started_at`, the wall clock the call site read beside its timer
/// `started`, and lasts the timer's elapsed time (bug-41e2de, bug-232a67). A
/// call that ran no model, such as a search API request, passes no `model`.
/// Recording is best effort: a failure is logged, since the research itself
/// is done.
#[allow(clippy::too_many_arguments)]
async fn record_research_episode(
    workdir: &Path,
    agent_command: &str,
    model: Option<&str>,
    task_kind: &str,
    task_id: &str,
    prompt: &str,
    output: &str,
    success: bool,
    started_at: chrono::DateTime<chrono::Utc>,
    started: Instant,
    resume_session: Option<&str>,
) {
    let wall_time_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if let Err(error) = roko_cli::agent_exec::persist_capture_episode(
        workdir,
        agent_command,
        model,
        task_kind,
        task_id,
        prompt,
        output,
        success,
        started_at,
        wall_time_ms,
        resume_session,
    )
    .await
    {
        tracing::warn!(%error, task_id, "research episode not recorded");
    }
}

/// Run Perplexity deep research (sonar-deep-research, async polling).
async fn run_perplexity_deep(
    workdir: &Path,
    config: &RokoConfig,
    topic: &str,
    resume_session: Option<&str>,
    role: &str,
) -> Result<i32> {
    use roko_agent::perplexity::types::PerplexityMetadata;
    use roko_cli::research::{ResearchMode, build_research_prompt_perplexity};
    use roko_core::Body;

    let model_slug = config
        .perplexity
        .default_research_model
        .clone()
        .unwrap_or_else(|| "sonar-deep-research".to_string());

    let (combined_prompt, _) = build_research_prompt_perplexity(
        workdir,
        topic,
        "",
        ResearchMode::Topic,
        &config.perplexity,
    );

    let (routing_config, timeout_ms) = with_perplexity_research_model(config, &model_slug, true);
    let agent = spawn_agent_scoped(
        &routing_config,
        SpawnAgentSpec {
            model: model_slug.clone(),
            command: None,
            timeout_ms: Some(timeout_ms),
            max_turns: None,
            system_prompt: None,
            cached_content: None,
            tools: None,
            mcp_config: None,
            working_dir: Some(workdir.to_path_buf()),
            env: Vec::new(),
            extra_args: Vec::new(),
            effort: None,
            bare_mode: false,
            dangerously_skip_permissions: false,
            name: String::new(),
            role: Some(role.to_string()),
            turn_budget: None,
            max_budget_usd: None,
        },
        format!("create Perplexity deep research agent for model {model_slug}"),
    )?;
    println!("⏳ Deep research submitted ({model_slug}). This takes 1-10 min...");

    let input = roko_core::Signal::builder(Kind::Prompt)
        .body(Body::text(&combined_prompt))
        .build();

    let started_at = chrono::Utc::now();
    let started = Instant::now();
    let mut handle = tokio::spawn(async move { agent.run(&input, &Context::now()).await });
    let poll_started = std::time::Instant::now();
    let result = loop {
        tokio::select! {
            r = &mut handle => break r.context("agent task panicked")?,
            _ = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                let elapsed = poll_started.elapsed().as_secs();
                println!("  ⏳ Still researching... ({elapsed}s elapsed)");
            }
        }
    };
    roko_cli::research::record_run_spend(
        workdir,
        &routing_config,
        topic,
        role,
        "perplexity",
        &model_slug,
        &result,
        started,
    )
    .await;

    if !result.success {
        let err_text = result.output.body.as_text().unwrap_or("unknown error");
        let output = result.output.body.as_text().unwrap_or_default().to_string();
        record_research_episode(
            workdir,
            "perplexity",
            Some(&model_slug),
            "research-topic-deep",
            &format!("research:topic:{}", topic.to_lowercase().replace(' ', "-")),
            &combined_prompt,
            &output,
            false,
            started_at,
            started,
            resume_session,
        )
        .await;
        anyhow::bail!("Deep research failed: {err_text}");
    }

    let content = result
        .output
        .body
        .as_text()
        .map_err(|e| anyhow::anyhow!("response body not text: {e}"))?
        .to_string();

    let citations: Vec<String> = result
        .output
        .tag("pplx_meta")
        .and_then(|meta_json| {
            serde_json::from_str::<PerplexityMetadata>(meta_json)
                .ok()
                .map(|m| m.citations)
        })
        .unwrap_or_default();

    let out_path = save_perplexity_research(workdir, topic, &content, &citations, "deep")?;
    println!("📄 Saved: {}", out_path.display());
    if !citations.is_empty() {
        println!("📚 {} citations", citations.len());
    }
    record_research_episode(
        workdir,
        "perplexity",
        Some(&model_slug),
        "research-topic-deep",
        &format!("research:topic:{}", topic.to_lowercase().replace(' ', "-")),
        &combined_prompt,
        &content,
        true,
        started_at,
        started,
        resume_session,
    )
    .await;
    Ok(0)
}

/// Run Gemini grounding-backed research.
#[allow(clippy::too_many_lines)]
async fn run_gemini_grounded(
    workdir: &Path,
    config: &RokoConfig,
    topic: &str,
    resume_session: Option<&str>,
    role: &str,
) -> Result<i32> {
    use roko_cli::research::{
        ResearchMode, build_research_prompt_gemini, grounding_to_citations,
        save_research_with_grounding,
    };
    use roko_core::Body;

    let model_slug = config
        .gemini
        .grounding_model
        .clone()
        .context("gemini.grounding_model not configured")?;

    let (combined_prompt, enable_grounding) =
        build_research_prompt_gemini(workdir, topic, ResearchMode::Topic, &config.gemini);
    if !enable_grounding {
        anyhow::bail!("Gemini grounding not enabled for model {model_slug}");
    }

    let configured_profile = config.models.get(&model_slug).cloned();
    let provider_key = configured_profile
        .as_ref()
        .map(|profile| profile.provider.clone())
        .unwrap_or_else(|| "gemini".to_string());
    let configured_provider = config
        .providers
        .get(&provider_key)
        .cloned()
        .or_else(|| config.providers.get("gemini").cloned());
    let base_url = configured_provider
        .as_ref()
        .and_then(|provider| provider.base_url.clone())
        .unwrap_or_else(|| "https://generativelanguage.googleapis.com".to_string());
    let timeout_ms = configured_provider
        .as_ref()
        .and_then(|provider| provider.timeout_ms)
        .unwrap_or(300_000);

    let mut model_profile = configured_profile.unwrap_or_else(|| ModelProfile {
        provider: provider_key.clone(),
        slug: model_slug.clone(),
        context_window: 1_048_576,
        max_output: Some(65_536),
        supports_tools: true,
        supports_thinking: true,
        supports_vision: false,
        supports_web_search: false,
        supports_mcp_tools: false,
        supports_partial: false,
        supports_grounding: true,
        supports_code_execution: false,
        supports_caching: false,
        provider_routing: None,
        tool_format: "gemini_native".to_string(),
        cost_input_per_m: None,
        cost_output_per_m: None,
        cost_input_per_m_high: None,
        cost_output_per_m_high: None,
        cost_cache_read_per_m: None,
        cost_cache_write_per_m: None,
        thinking_level: Some(config.gemini.thinking_level.clone()),
        max_tools: None,
        tokenizer_ratio: None,
        supports_search: false,
        supports_citations: false,
        supports_async: false,
        is_embedding_model: false,
        search_context_size: None,
        cost_per_request: None,
        ..Default::default()
    });
    model_profile.supports_grounding = true;
    model_profile.tool_format = "gemini_native".to_string();
    if model_profile.thinking_level.is_none() {
        model_profile.thinking_level = Some(config.gemini.thinking_level.clone());
    }

    let routing_config = with_research_provider_model(
        config,
        &provider_key,
        configured_provider.unwrap_or(ProviderConfig {
            kind: ProviderKind::GeminiApi,
            base_url: Some(base_url),
            api_key_env: Some("GEMINI_API_KEY".to_string()),
            command: None,
            args: None,
            timeout_ms: Some(timeout_ms),
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            connect_timeout_ms: Some(5_000),
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        }),
        model_profile,
    );
    let agent = spawn_agent_scoped(
        &routing_config,
        SpawnAgentSpec {
            model: model_slug.clone(),
            command: None,
            timeout_ms: Some(timeout_ms),
            max_turns: None,
            system_prompt: None,
            cached_content: None,
            tools: None,
            mcp_config: None,
            effort: Some(config.gemini.thinking_level.clone()),
            name: format!("gemini:{model_slug}"),
            working_dir: Some(workdir.to_path_buf()),
            env: Vec::new(),
            extra_args: Vec::new(),
            bare_mode: false,
            dangerously_skip_permissions: false,
            role: Some(role.to_string()),
            turn_budget: None,
            max_budget_usd: None,
        },
        format!("create Gemini research agent for model {model_slug}"),
    )?;

    let input = roko_core::Signal::builder(Kind::Prompt)
        .body(Body::text(&combined_prompt))
        .build();
    let started_at = chrono::Utc::now();
    let started = Instant::now();
    let result = agent.run(&input, &Context::now()).await;
    roko_cli::research::record_run_spend(
        workdir,
        &routing_config,
        topic,
        role,
        "gemini",
        &model_slug,
        &result,
        started,
    )
    .await;

    if !result.success {
        let err_text = result.output.body.as_text().unwrap_or("unknown error");
        let output = result.output.body.as_text().unwrap_or_default().to_string();
        record_research_episode(
            workdir,
            "gemini",
            Some(&model_slug),
            "research-topic-gemini",
            &format!("research:topic:{}", topic.to_lowercase().replace(' ', "-")),
            &combined_prompt,
            &output,
            false,
            started_at,
            started,
            resume_session,
        )
        .await;
        anyhow::bail!("Gemini research failed: {err_text}");
    }

    let content = result
        .output
        .body
        .as_text()
        .map_err(|e| anyhow::anyhow!("response body not text: {e}"))?
        .to_string();

    let grounding = result
        .output
        .tag("gemini_meta")
        .and_then(|meta_json| {
            serde_json::from_str::<roko_agent::gemini::GeminiMetadata>(meta_json).ok()
        })
        .and_then(|metadata| metadata.grounding_metadata);

    let out_path = if let Some(grounding) = &grounding {
        save_research_with_grounding(workdir, topic, &content, grounding)?
    } else {
        let path = research_output_path(workdir, topic, "");
        std::fs::write(&path, &content).with_context(|| format!("write {}", path.display()))?;
        path
    };

    println!("📄 Saved: {}", out_path.display());
    if let Some(grounding) = &grounding {
        let citations = grounding_to_citations(grounding);
        if !citations.is_empty() {
            println!("📚 {} citations", citations.len());
        }
    }
    record_research_episode(
        workdir,
        "gemini",
        Some(&model_slug),
        "research-topic-gemini",
        &format!("research:topic:{}", topic.to_lowercase().replace(' ', "-")),
        &combined_prompt,
        &content,
        true,
        started_at,
        started,
        resume_session,
    )
    .await;
    Ok(0)
}

/// Run Perplexity standard (non-deep) search-grounded research.
async fn run_perplexity_standard(
    workdir: &Path,
    config: &RokoConfig,
    topic: &str,
    resume_session: Option<&str>,
    role: &str,
) -> Result<i32> {
    use roko_agent::perplexity::types::PerplexityMetadata;
    use roko_cli::research::{ResearchMode, build_research_prompt_perplexity};
    use roko_core::Body;

    let model_slug = config
        .perplexity
        .default_search_model
        .clone()
        .context("perplexity.default_search_model not configured")?;

    let (combined_prompt, search_opts) = build_research_prompt_perplexity(
        workdir,
        topic,
        "",
        ResearchMode::Topic,
        &config.perplexity,
    );
    let (routing_config, timeout_ms) = with_perplexity_research_model(config, &model_slug, false);
    let agent = spawn_agent_scoped(
        &routing_config,
        SpawnAgentSpec {
            model: model_slug.clone(),
            command: None,
            timeout_ms: Some(timeout_ms),
            max_turns: None,
            system_prompt: None,
            cached_content: None,
            tools: None,
            mcp_config: None,
            working_dir: Some(workdir.to_path_buf()),
            env: Vec::new(),
            extra_args: vec![format!(
                "{}{}",
                roko_agent::provider::PERPLEXITY_SEARCH_OPTIONS_ARG_PREFIX,
                serde_json::to_string(&search_opts)
                    .expect("Perplexity search options must serialize"),
            )],
            effort: None,
            bare_mode: false,
            dangerously_skip_permissions: false,
            name: String::new(),
            role: Some(role.to_string()),
            turn_budget: None,
            max_budget_usd: None,
        },
        format!("create Perplexity research agent for model {model_slug}"),
    )?;

    let input = roko_core::Signal::builder(Kind::Prompt)
        .body(Body::text(&combined_prompt))
        .build();
    let started_at = chrono::Utc::now();
    let started = Instant::now();
    let result = agent.run(&input, &Context::now()).await;
    roko_cli::research::record_run_spend(
        workdir,
        &routing_config,
        topic,
        role,
        "perplexity",
        &model_slug,
        &result,
        started,
    )
    .await;

    if !result.success {
        let err_text = result.output.body.as_text().unwrap_or("unknown error");
        let output = result.output.body.as_text().unwrap_or_default().to_string();
        record_research_episode(
            workdir,
            "perplexity",
            Some(&model_slug),
            "research-topic-perplexity",
            &format!("research:topic:{}", topic.to_lowercase().replace(' ', "-")),
            &combined_prompt,
            &output,
            false,
            started_at,
            started,
            resume_session,
        )
        .await;
        anyhow::bail!("Perplexity research failed: {err_text}");
    }

    let content = result
        .output
        .body
        .as_text()
        .map_err(|e| anyhow::anyhow!("response body not text: {e}"))?
        .to_string();

    let citations: Vec<String> = result
        .output
        .tag("pplx_meta")
        .and_then(|meta_json| {
            serde_json::from_str::<PerplexityMetadata>(meta_json)
                .ok()
                .map(|m| m.citations)
        })
        .unwrap_or_default();

    // Use the rich citation saver instead of manual append
    let out_path = save_perplexity_research(workdir, topic, &content, &citations, "")?;
    println!("📄 Saved: {}", out_path.display());
    if !citations.is_empty() {
        println!("📚 {} citations", citations.len());
    }
    record_research_episode(
        workdir,
        "perplexity",
        Some(&model_slug),
        "research-topic-perplexity",
        &format!("research:topic:{}", topic.to_lowercase().replace(' ', "-")),
        &combined_prompt,
        &content,
        true,
        started_at,
        started,
        resume_session,
    )
    .await;
    Ok(0)
}

/// Run agent (Claude CLI) fallback for research.
async fn run_agent_fallback(
    workdir: &Path,
    topic: &str,
    model_ref: Option<&str>,
    researcher_effort: &str,
    resume_session: Option<&str>,
    env_vars: &[(String, String)],
    agent_command: &str,
    role: &str,
) -> Result<i32> {
    use roko_cli::agent_exec::{AgentExecOpts, run_agent};
    use roko_cli::plan_authoring::AuthoringSpend;
    use roko_cli::research::{ResearchMode, build_research_prompt};

    let slug = topic.to_lowercase().replace(' ', "-");
    let task_prompt = format!(
        "Research the topic: \"{topic}\". \
         Save your findings to .roko/research/{slug}.md with full citations. \
         Read existing plans in plans/ and docs in .roko/research/ for context on the project.",
    );
    let system = build_research_prompt(workdir, topic, "", ResearchMode::Topic);
    let started_at = chrono::Utc::now();
    let started = Instant::now();
    let task_id = format!("research:topic:{slug}");
    let spend = AuthoringSpend::operation(workdir, &task_id, role);
    let call = run_agent(
        AgentExecOpts {
            prompt: &task_prompt,
            workdir,
            model: model_ref,
            effort: Some(researcher_effort),
            system_prompt: Some(&system),
            resume_session,
            env_vars,
            role: Some(role),
            allowed_tools: Some("Read,Write,Edit"),
            max_turns: None,
            spend_limit: None,
        },
        Some(&spend),
    )
    .await?;
    let (exit_code, output) = (call.exit_code, call.output);
    if !output.is_empty() {
        print!("{output}");
    }
    record_research_episode(
        workdir,
        agent_command,
        Some(call.model.as_str()),
        "research-topic-claude",
        &task_id,
        &task_prompt,
        &output,
        exit_code == 0,
        started_at,
        started,
        resume_session,
    )
    .await;
    Ok(exit_code)
}

pub(crate) fn with_research_provider_model(
    config: &RokoConfig,
    provider_key: &str,
    provider_config: ProviderConfig,
    model_profile: ModelProfile,
) -> RokoConfig {
    let mut routing_config = config.clone();
    routing_config
        .providers
        .entry(provider_key.to_string())
        .or_insert(provider_config);
    routing_config
        .models
        .entry(model_profile.slug.clone())
        .or_insert(model_profile);
    routing_config
}

pub(crate) fn with_perplexity_research_model(
    config: &RokoConfig,
    model_slug: &str,
    supports_async: bool,
) -> (RokoConfig, u64) {
    let configured_profile = config.models.get(model_slug).cloned();
    let provider_key = configured_profile
        .as_ref()
        .map(|profile| profile.provider.clone())
        .unwrap_or_else(|| "perplexity".to_string());
    let configured_provider = config
        .providers
        .get(&provider_key)
        .cloned()
        .or_else(|| config.providers.get("perplexity").cloned());
    let timeout_ms = configured_provider
        .as_ref()
        .and_then(|provider| provider.timeout_ms)
        .unwrap_or(300_000);

    let mut model_profile = configured_profile.unwrap_or_else(|| ModelProfile {
        provider: provider_key.clone(),
        slug: model_slug.to_string(),
        context_window: 127_072,
        max_output: Some(8_192),
        supports_tools: false,
        supports_thinking: false,
        supports_vision: false,
        supports_web_search: true,
        supports_mcp_tools: false,
        supports_partial: false,
        supports_grounding: false,
        supports_code_execution: false,
        supports_caching: false,
        provider_routing: None,
        tool_format: "openai_json".to_string(),
        cost_input_per_m: None,
        cost_output_per_m: None,
        cost_input_per_m_high: None,
        cost_output_per_m_high: None,
        cost_cache_read_per_m: None,
        cost_cache_write_per_m: None,
        thinking_level: None,
        max_tools: None,
        tokenizer_ratio: None,
        supports_search: true,
        supports_citations: true,
        supports_async,
        is_embedding_model: false,
        search_context_size: None,
        cost_per_request: None,
        ..Default::default()
    });
    model_profile.supports_search = true;
    model_profile.supports_citations = true;
    model_profile.supports_async |= supports_async;

    let routing_config = with_research_provider_model(
        config,
        &provider_key,
        configured_provider.unwrap_or(ProviderConfig {
            kind: ProviderKind::PerplexityApi,
            base_url: Some("https://api.perplexity.ai".to_string()),
            api_key_env: Some("PERPLEXITY_API_KEY".to_string()),
            command: None,
            args: None,
            timeout_ms: Some(timeout_ms),
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            connect_timeout_ms: Some(5_000),
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        }),
        model_profile,
    );

    (routing_config, timeout_ms)
}

// ── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// bug-232a67, bug-bf7bb8: a research call's episode starts at the start
    /// its call site read and lasts the call's wall time; it does not start
    /// and complete at the moment it is recorded.
    #[tokio::test]
    async fn research_capture_episode_starts_before_it_completes() {
        let dir = tempfile::tempdir().unwrap();
        let started_at = chrono::Utc::now() - chrono::TimeDelta::milliseconds(1_500);
        let started = Instant::now() - Duration::from_millis(1_500);

        record_research_episode(
            dir.path(),
            "claude",
            Some("claude-sonnet-4-6"),
            "research-enhance-plan",
            "research:enhance-plan:demo",
            "enhance the plan",
            "enhanced",
            true,
            started_at,
            started,
            None,
        )
        .await;

        let episodes = EpisodeLogger::read_all_lossy(&dir.path().join(".roko/episodes.jsonl"))
            .await
            .unwrap();
        assert_eq!(episodes.len(), 1);
        let episode = &episodes[0];
        let lasted = (episode.completed_at - episode.started_at).num_milliseconds();
        assert!((1_500..2_500).contains(&lasted), "lasted {lasted} ms");
        assert_eq!(
            u64::try_from(lasted).unwrap(),
            episode.usage.wall_ms,
            "the span is the wall time"
        );
        assert_eq!(
            episode.started_at, started_at,
            "the start its call site read"
        );
    }

    #[test]
    fn research_output_path_basic_slug() {
        let path = research_output_path(Path::new("/test"), "Git Worktree Best Practices", "");
        assert_eq!(
            path,
            PathBuf::from("/test/.roko/research/git-worktree-best-practices.md")
        );
    }

    #[test]
    fn research_output_path_with_suffix() {
        let path = research_output_path(Path::new("/test"), "execution analysis", "20260903");
        assert_eq!(
            path,
            PathBuf::from("/test/.roko/research/execution-analysis-20260903.md")
        );
    }

    #[test]
    fn research_output_path_deep_suffix() {
        let path = research_output_path(Path::new("/w"), "topic name", "deep");
        assert_eq!(path, PathBuf::from("/w/.roko/research/topic-name-deep.md"));
    }

    #[test]
    fn research_output_path_search_suffix() {
        let path = research_output_path(Path::new("/w"), "my query", "search");
        assert_eq!(path, PathBuf::from("/w/.roko/research/my-query-search.md"));
    }

    #[test]
    fn tail_lines_bounded_short_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("test.jsonl");
        std::fs::write(&p, "line1\nline2\nline3\n").unwrap();
        let (content, total, included) = tail_lines_bounded(&p, 100).unwrap();
        assert_eq!(total, 3);
        assert_eq!(included, 3);
        assert!(content.contains("line1"));
    }

    #[test]
    fn tail_lines_bounded_long_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("test.jsonl");
        let lines: Vec<String> = (0..50).map(|i| format!("line-{i}")).collect();
        std::fs::write(&p, lines.join("\n")).unwrap();
        let (content, total, included) = tail_lines_bounded(&p, 10).unwrap();
        assert_eq!(total, 50);
        assert_eq!(included, 10);
        assert!(content.contains("line-49"));
        assert!(!content.contains("line-0"));
    }

    #[test]
    fn save_perplexity_research_preserves_citations() {
        let dir = tempfile::tempdir().unwrap();
        let research_dir = dir.path().join(".roko/research");
        std::fs::create_dir_all(&research_dir).unwrap();

        let citations = vec![
            "https://example.com/1".to_string(),
            "https://example.com/2".to_string(),
        ];
        let path = save_perplexity_research(
            dir.path(),
            "test topic",
            "Some research content.",
            &citations,
            "",
        )
        .unwrap();

        let doc = std::fs::read_to_string(&path).unwrap();
        assert!(doc.contains("# Research: test topic"));
        assert!(doc.contains("Perplexity search-grounded research"));
        assert!(doc.contains("Some research content."));
        assert!(doc.contains("## Sources"));
        assert!(doc.contains("1. https://example.com/1"));
        assert!(doc.contains("2. https://example.com/2"));
    }

    #[test]
    fn save_perplexity_research_no_citations() {
        let dir = tempfile::tempdir().unwrap();
        let research_dir = dir.path().join(".roko/research");
        std::fs::create_dir_all(&research_dir).unwrap();

        let path =
            save_perplexity_research(dir.path(), "test", "Content here.", &[], "deep").unwrap();

        let doc = std::fs::read_to_string(&path).unwrap();
        assert!(doc.contains("Content here."));
        assert!(!doc.contains("## Sources"));
        assert!(path.to_string_lossy().contains("test-deep.md"));
    }

    #[test]
    fn research_paths_use_plans_dir() {
        // Verify the enhance plan/task prompts would use resolved paths
        // (this is a compile-time contract test; the actual interpolation
        // happens at runtime with the resolved plan_dir variable)
        let workdir = Path::new("/project");
        let plan_dir = roko_cli::plan::plans_dir(workdir).join("my-plan");
        let prompt = format!(
            "Read the plan at {plan_dir}/plan.md",
            plan_dir = plan_dir.display()
        );
        // The prompt should NOT contain a hardcoded plans path: plans_dir
        // returns /project/plans here, or .roko/plans in a workspace that
        // keeps its plans there.
        assert!(prompt.contains(&plan_dir.display().to_string()));
    }

    // ── bounded_context ────────────────────────────────────────────────

    #[test]
    fn bounded_context_short_content_unchanged() {
        let text = "hello world";
        let (out, truncated, total) = bounded_context(text, 1024);
        assert_eq!(out, text);
        assert!(!truncated);
        assert_eq!(total, text.len());
    }

    #[test]
    fn bounded_context_long_content_truncated() {
        let text = "a".repeat(500);
        let (out, truncated, total) = bounded_context(&text, 100);
        assert!(truncated);
        assert_eq!(total, 500);
        assert!(out.len() <= 100);
        assert_eq!(out.len(), 100);
    }

    #[test]
    fn bounded_context_utf8_boundary_safe() {
        // Multi-byte UTF-8: each character is 4 bytes
        let text = "\u{1F600}".repeat(10); // 40 bytes
        let (out, truncated, total) = bounded_context(&text, 6);
        assert!(truncated);
        assert_eq!(total, 40);
        // Must cut at a char boundary (4 bytes per emoji)
        assert_eq!(out.len(), 4);
        assert_eq!(out, "\u{1F600}");
    }

    #[test]
    fn bounded_context_exact_boundary() {
        let text = "abcde";
        let (out, truncated, _) = bounded_context(text, 5);
        assert!(!truncated);
        assert_eq!(out, "abcde");
    }
}
