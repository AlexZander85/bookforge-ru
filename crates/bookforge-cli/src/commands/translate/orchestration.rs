use super::*;
use crate::progress::finalize_reporter;

pub(super) fn apply_ru_full_preset(args: &mut TranslateArgs) {
    if !args.ru_full {
        return;
    }
    args.auto_bible = true;
    args.validate_output = true;
    // D1/F04: RU full runs one coherent pipeline (Book Bible -> Draft ->
    // Pure-Rust QA -> Screener -> surgical patch_judge -> EPUB). Do not enable
    // the duplicate LLM `--qa all` pass or the blind `correct_batch` rewrite;
    // explicit user overrides for --qa/--double-check/--auto-correct are kept.
}

pub(super) fn validate_ru_full_target(args: &TranslateArgs) -> Result<()> {
    if args.ru_full && !bookforge_llm::is_russian_target(&args.language.target) {
        anyhow::bail!(
            "--ru-full requires a Russian target (--target ru); got '{}'. RU QA and patch_judge checks are Russian-only",
            args.language.target
        );
    }
    Ok(())
}

pub async fn run(
    mut args: TranslateArgs,
    cancel_token: tokio_util::sync::CancellationToken,
) -> Result<()> {
    apply_ru_full_preset(&mut args);
    validate_ru_full_target(&args)?;
    // Apply provider preset if specified (before explicit CLI overrides)
    let effective_provider = apply_provider_preset(&args.provider, args.provider_preset);
    let (settings, plan_application) = resolve_settings_and_plan(&args, &effective_provider)?;

    let output = args
        .out
        .clone()
        .unwrap_or_else(|| default_output_path(&args.input, &args.language.target));
    let inputs = std::iter::once(&args.input)
        .chain(&args.glossary)
        .chain(&args.entities)
        .chain(&args.style)
        .chain(&args.bilingual_css)
        .map(PathBuf::as_path);
    crate::commands::output::preflight_paths(
        inputs,
        std::path::Path::new(".bookforge/jobs.sqlite"),
        &output,
        args.progress_jsonl.as_deref(),
    )?;
    let _export = crate::commands::output::reserve_export(
        &JobStore::open_default()?,
        None,
        &output,
        args.progress_jsonl.as_deref(),
    )?;
    let config = TranslationConfig {
        source_language: args.language.source.clone(),
        target_language: args.language.target.clone(),
        provider: effective_provider.provider.clone(),
        model: effective_provider.model.clone(),
        concurrency: settings.scheduler.concurrency,
        max_attempts: settings.scheduler.max_attempts,
        output,
    };

    if human_stdout_enabled(args.ui) {
        println!("Input: {}", args.input.display());
        println!("Output: {}", config.output.display());
        println!("Target: {}", config.target_language);
        println!("Provider: {}", config.provider);
        println!("Profile: {:?}", args.profile);
        println!("Concurrency: {}", config.concurrency);
        println!("Batch enabled: {}", settings.batch.enabled);

        if settings.batch.enabled {
            println!("Batch target tokens: {}", settings.batch.target_tokens);
            println!("Batch max items: {}", settings.batch.max_items);
        }
    }

    let reporter = crate::progress::ProgressReporter::spawn_with_options(
        args.ui,
        args.progress_jsonl.clone(),
        false,
        Some(cancel_token.clone()),
    );
    let progress_sink = reporter.sink();

    if let Some(message) = retry_amplification_warning(&settings) {
        progress_sink.emit(bookforge_core::ProgressEvent::Warning {
            kind: "retry_amplification".to_string(),
            message: message.clone(),
            timestamp_ms: bookforge_core::progress::now_ms(),
        });
        eprintln!("warn: {message}");
    }

    let run_result = async {
        match config.provider.as_str() {
            "mock" => {
                run_mock_translation(
                    &args.input,
                    &config,
                    &effective_provider,
                    &args,
                    &settings,
                    plan_application,
                    &cancel_token,
                    progress_sink,
                )
                .await
            }
            p if bookforge_core::providers::is_supported_cloud_provider(p) => {
                run_openai_compatible_translation(
                    &args.input,
                    &config,
                    &effective_provider,
                    &args,
                    &settings,
                    plan_application,
                    &cancel_token,
                    progress_sink,
                )
                .await
            }
            _ => {
                anyhow::bail!("unsupported translation provider '{}'", config.provider)
            }
        }
    }
    .await;

    finalize_reporter(run_result, reporter).await
}

pub(super) struct PlanApplication {
    pub(super) book: bookforge_core::ir::Book,
    pub(super) applied_plan: bookforge_core::run_snapshot::AppliedPlanSnapshot,
}

pub(super) fn resolve_settings_and_plan(
    args: &TranslateArgs,
    effective_provider: &CliProviderArgs,
) -> Result<(ResolvedRunSettings, Option<PlanApplication>)> {
    let mut settings = resolve_settings(args);
    if !args.plan {
        return Ok((settings, None));
    }

    let book = read_book(&args.input)?;
    let plan = crate::commands::plan::plan_book(
        &book,
        &args.input,
        args.language.source.as_deref(),
        &args.language.target,
        &effective_provider.provider,
        effective_provider.model.as_deref(),
    )?;
    let applied_plan = apply_plan_recommendations(args, &mut settings, &plan);
    Ok((settings, Some(PlanApplication { book, applied_plan })))
}

pub(super) fn human_stdout_enabled(ui: crate::progress::UiMode) -> bool {
    // The TUI owns the screen, and machine-JSON modes own the stdout stream,
    // so suppress plain stdout/stderr prints that would corrupt them
    // (UI-22; single source of truth in `UiMode` so `json-v1` cannot drift).
    ui.human_stdout()
}

#[allow(clippy::too_many_arguments)]
async fn run_mock_translation(
    input: &PathBuf,
    config: &TranslationConfig,
    provider_args: &CliProviderArgs,
    cli_args: &TranslateArgs,
    settings: &ResolvedRunSettings,
    plan_application: Option<PlanApplication>,
    cancel_token: &tokio_util::sync::CancellationToken,
    progress: Arc<dyn bookforge_core::ProgressSink>,
) -> Result<()> {
    run_mock_translation_with_store(
        input,
        config,
        provider_args,
        cli_args,
        settings,
        plan_application,
        cancel_token,
        progress,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_mock_translation_with_store(
    input: &PathBuf,
    config: &TranslationConfig,
    provider_args: &CliProviderArgs,
    cli_args: &TranslateArgs,
    settings: &ResolvedRunSettings,
    plan_application: Option<PlanApplication>,
    cancel_token: &tokio_util::sync::CancellationToken,
    progress: Arc<dyn bookforge_core::ProgressSink>,
    store: Option<JobStore>,
) -> Result<()> {
    let model = config
        .model
        .clone()
        .unwrap_or_else(|| bookforge_core::providers::MOCK_DEFAULT_MODEL.to_string());
    let provider = MockProvider::new(mock_mode(&model), &config.target_language)
        .with_cancel(cancel_token.clone());
    run_translation_with_store(
        input,
        config,
        provider_args,
        cli_args,
        settings,
        plan_application,
        ProviderRun {
            provider,
            model,
            prompt_version: if settings.batch.enabled {
                PromptVersion::BatchV5.as_str()
            } else {
                PromptVersion::V3.as_str()
            },
            base_url: None,
            api_key_env: None,
            model_context_tokens: settings.provider.model_context_tokens,
            max_output_tokens: settings.provider.max_output_tokens,
            batch_max_output_tokens: settings.provider.batch_max_output_tokens,
            compact_prompts: settings.compact_prompts,
            cancel_token: cancel_token.clone(),
            gemini_manager: None,
            pilot_editor: None,
        },
        progress,
        store,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_openai_compatible_translation(
    input: &PathBuf,
    config: &TranslationConfig,
    provider_args: &CliProviderArgs,
    cli_args: &TranslateArgs,
    settings: &ResolvedRunSettings,
    plan_application: Option<PlanApplication>,
    cancel_token: &tokio_util::sync::CancellationToken,
    progress: Arc<dyn bookforge_core::ProgressSink>,
) -> Result<()> {
    run_openai_compatible_translation_with_store(
        input,
        config,
        provider_args,
        cli_args,
        settings,
        plan_application,
        cancel_token,
        progress,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_openai_compatible_translation_with_store(
    input: &PathBuf,
    config: &TranslationConfig,
    provider_args: &CliProviderArgs,
    cli_args: &TranslateArgs,
    settings: &ResolvedRunSettings,
    plan_application: Option<PlanApplication>,
    cancel_token: &tokio_util::sync::CancellationToken,
    progress: Arc<dyn bookforge_core::ProgressSink>,
    store: Option<JobStore>,
) -> Result<()> {
    let mut provider_config = provider_config(
        &config.provider,
        config.model.as_deref(),
        provider_args.base_url.as_deref(),
        provider_args.api_key_env.as_deref(),
        settings.provider.timeout_seconds,
        settings.provider.provider_max_attempts,
        settings.provider.reasoning_mode,
        settings.provider.retry_after_policy,
        settings.provider.max_backoff_seconds,
        settings.provider.max_idle_per_host,
        settings.provider.json_mode,
    )?;
    provider_config.json_mode = settings.provider.json_mode;
    if cli_args.gemini_key_pool && config.provider == "gemini" {
        let keys = bookforge_llm::discover_gemini_keys_from_env();
        if keys.is_empty() {
            anyhow::bail!(
                "--gemini-key-pool was set, but no GEMINI_API_KEYS or GEMINI_API_KEY* env vars were found"
            );
        }
        let mut pool_providers = Vec::with_capacity(keys.len());
        for ks in &keys {
            let p = OpenAiCompatibleProvider::new_with_cancel_and_proxy(
                provider_config.clone(),
                cancel_token.clone(),
                cli_args.gemini_proxy.as_deref(),
            )?
            .with_bearer_credential(Some(ks.expose().to_string()));
            pool_providers.push(p);
        }
        let model = pool_providers[0].model().to_string();
        tracing::info!(
            key_count = pool_providers.len(),
            model = %model,
            "using opt-in Gemini multi-key rotator pool"
        );
        let pilot_editor = build_pilot_editor(
            cli_args,
            config,
            settings,
            Some(&provider_config.base_url),
            Some(&provider_config.api_key_env),
            cancel_token.clone(),
        );
        let shared_manager = bookforge_llm::KeyManagerV106::new(
            keys.len(),
            bookforge_llm::gemini_free_tier_pool_config(keys.len()),
        );
        let pool_provider = bookforge_llm::MultiKeyProvider::new_shared(
            model.clone(),
            pool_providers,
            shared_manager.clone(),
        );
        progress.emit(bookforge_core::ProgressEvent::RuntimeConfigResolved {
            profile: format!("{:?}", settings.profile),
            provider_preset: cli_args.provider_preset.map(|preset| format!("{preset:?}")),
            provider: config.provider.clone(),
            model: model.clone(),
            concurrency: settings.scheduler.concurrency,
            max_attempts: settings.scheduler.max_attempts,
            provider_max_attempts: settings.provider.provider_max_attempts,
            validation_max_attempts: settings.provider.validation_max_attempts,
            retry_after_policy: format!("{:?}", settings.provider.retry_after_policy),
            max_backoff_seconds: settings.provider.max_backoff_seconds,
            timeout_seconds: settings.provider.timeout_seconds,
            batch_enabled: settings.batch.enabled,
            batch_target_tokens: settings.batch.target_tokens,
            batch_max_items: settings.batch.max_items,
            adaptive_batch_sizing: settings.batch.adaptive_sizing,
            adaptive_concurrency: settings.adaptive_concurrency,
            compact_prompts: settings.compact_prompts,
            thinking_disabled: settings.provider.reasoning_mode.is_disabled(),
            reasoning_mode: Some(settings.provider.reasoning_mode),
            json_mode: format!("{:?}", settings.provider.json_mode),
            model_context_tokens: settings.provider.model_context_tokens,
            max_output_tokens: settings.provider.max_output_tokens,
            batch_max_output_tokens: settings.provider.batch_max_output_tokens,
            timestamp_ms: bookforge_core::progress::now_ms(),
        });
        return run_translation_with_store(
            input,
            config,
            provider_args,
            cli_args,
            settings,
            plan_application,
            ProviderRun {
                provider: pool_provider,
                model,
                prompt_version: if settings.batch.enabled {
                    PromptVersion::BatchV5.as_str()
                } else {
                    PromptVersion::V3.as_str()
                },
                base_url: Some(provider_config.base_url),
                api_key_env: Some("GEMINI_API_KEYS".to_string()),
                model_context_tokens: settings.provider.model_context_tokens,
                max_output_tokens: settings.provider.max_output_tokens,
                batch_max_output_tokens: settings.provider.batch_max_output_tokens,
                compact_prompts: settings.compact_prompts,
                cancel_token: cancel_token.clone(),
                gemini_manager: Some(shared_manager),
                pilot_editor,
            },
            progress,
            store,
        )
        .await;
    }

    let provider = OpenAiCompatibleProvider::new_with_cancel_and_proxy(
        provider_config.clone(),
        cancel_token.clone(),
        cli_args.gemini_proxy.as_deref(),
    )?;
    let model = provider.model().to_string();
    progress.emit(bookforge_core::ProgressEvent::RuntimeConfigResolved {
        profile: format!("{:?}", settings.profile),
        provider_preset: cli_args.provider_preset.map(|preset| format!("{preset:?}")),
        provider: config.provider.clone(),
        model: model.clone(),
        concurrency: settings.scheduler.concurrency,
        max_attempts: settings.scheduler.max_attempts,
        provider_max_attempts: settings.provider.provider_max_attempts,
        validation_max_attempts: settings.provider.validation_max_attempts,
        retry_after_policy: format!("{:?}", settings.provider.retry_after_policy),
        max_backoff_seconds: settings.provider.max_backoff_seconds,
        timeout_seconds: settings.provider.timeout_seconds,
        batch_enabled: settings.batch.enabled,
        batch_target_tokens: settings.batch.target_tokens,
        batch_max_items: settings.batch.max_items,
        adaptive_batch_sizing: settings.batch.adaptive_sizing,
        adaptive_concurrency: settings.adaptive_concurrency,
        compact_prompts: settings.compact_prompts,
        thinking_disabled: settings.provider.reasoning_mode.is_disabled(),
        reasoning_mode: Some(settings.provider.reasoning_mode),
        json_mode: format!("{:?}", settings.provider.json_mode),
        model_context_tokens: settings.provider.model_context_tokens,
        max_output_tokens: settings.provider.max_output_tokens,
        batch_max_output_tokens: settings.provider.batch_max_output_tokens,
        timestamp_ms: bookforge_core::progress::now_ms(),
    });

    let pilot_editor = build_pilot_editor(
        cli_args,
        config,
        settings,
        Some(&provider_config.base_url),
        Some(&provider_config.api_key_env),
        cancel_token.clone(),
    );
    run_translation_with_store(
        input,
        config,
        provider_args,
        cli_args,
        settings,
        plan_application,
        ProviderRun {
            provider,
            model,
            prompt_version: if settings.batch.enabled {
                PromptVersion::BatchV5.as_str()
            } else {
                PromptVersion::V3.as_str()
            },
            base_url: Some(provider_config.base_url),
            api_key_env: Some(provider_config.api_key_env),
            model_context_tokens: settings.provider.model_context_tokens,
            max_output_tokens: settings.provider.max_output_tokens,
            batch_max_output_tokens: settings.provider.batch_max_output_tokens,
            compact_prompts: settings.compact_prompts,
            cancel_token: cancel_token.clone(),
            gemini_manager: None,
            pilot_editor,
        },
        progress,
        store,
    )
    .await
}

struct ProviderRun<P> {
    provider: P,
    model: String,
    prompt_version: &'static str,
    base_url: Option<String>,
    api_key_env: Option<String>,
    model_context_tokens: Option<u32>,
    max_output_tokens: Option<u32>,
    batch_max_output_tokens: Option<u32>,
    compact_prompts: bool,
    cancel_token: tokio_util::sync::CancellationToken,
    gemini_manager: Option<bookforge_llm::KeyManagerV106>,
    pilot_editor: Option<PilotEditor>,
}

/// STYLE-08 pilot editor (premium model, usually Gemini Helium) resolved from
/// `--double-check-*` or `--bible-*` endpoints.
enum PilotEditor {
    Mock(MockProvider),
    OpenAi(OpenAiCompatibleProvider),
    MultiKey(bookforge_llm::MultiKeyProvider<OpenAiCompatibleProvider>),
}

impl LlmProvider for PilotEditor {
    async fn complete(
        &self,
        request: CompletionRequest,
    ) -> std::result::Result<CompletionResponse, LlmError> {
        match self {
            Self::Mock(provider) => provider.complete(request).await,
            Self::OpenAi(provider) => provider.complete(request).await,
            Self::MultiKey(provider) => provider.complete(request).await,
        }
    }

    fn capabilities(&self) -> ProviderCapabilities {
        match self {
            Self::Mock(provider) => provider.capabilities(),
            Self::OpenAi(provider) => provider.capabilities(),
            Self::MultiKey(provider) => provider.capabilities(),
        }
    }

    fn is_reasoning(&self) -> bool {
        match self {
            Self::Mock(provider) => provider.is_reasoning(),
            Self::OpenAi(provider) => provider.is_reasoning(),
            Self::MultiKey(provider) => provider.is_reasoning(),
        }
    }

    fn quota_fallback_used(&self) -> bool {
        match self {
            Self::Mock(provider) => provider.quota_fallback_used(),
            Self::OpenAi(provider) => provider.quota_fallback_used(),
            Self::MultiKey(provider) => provider.quota_fallback_used(),
        }
    }
}

fn build_pilot_editor(
    cli_args: &TranslateArgs,
    config: &TranslationConfig,
    settings: &ResolvedRunSettings,
    primary_base_url: Option<&str>,
    primary_api_key_env: Option<&str>,
    cancel_token: tokio_util::sync::CancellationToken,
) -> Option<PilotEditor> {
    if !cli_args.ru_full
        || config.provider == "mock"
        || !bookforge_llm::is_russian_target(&config.target_language)
    {
        return None;
    }
    let (provider_name, model_override, base_url_override, api_key_override) =
        if let Some(provider) = cli_args.double_check_provider.as_deref() {
            (
                provider,
                cli_args.double_check_model.clone(),
                cli_args.double_check_base_url.clone(),
                cli_args.double_check_api_key_env.clone(),
            )
        } else {
            let provider = cli_args.bible_provider.as_deref()?;
            (
                provider,
                cli_args.bible_model.clone(),
                cli_args.bible_base_url.clone(),
                cli_args.bible_api_key_env.clone(),
            )
        };
    let provider_name = provider_name.trim();
    if provider_name.is_empty() {
        return None;
    }
    if provider_name == "mock" {
        return Some(PilotEditor::Mock(
            MockProvider::new(MockMode::Identity, &config.target_language)
                .with_cancel(cancel_token),
        ));
    }
    let same_provider = provider_name == config.provider;
    let model = model_override.or_else(|| {
        bookforge_core::providers::provider_defaults(provider_name)
            .and_then(|defaults| defaults.default_model)
            .map(str::to_string)
    });
    let Some(model) = model else {
        tracing::warn!(
            provider = provider_name,
            "pilot editor skipped: no model configured for the review provider"
        );
        return None;
    };
    let base_url = base_url_override
        .as_deref()
        .or_else(|| same_provider.then_some(primary_base_url).flatten());
    let api_key_env = api_key_override
        .as_deref()
        .or_else(|| same_provider.then_some(primary_api_key_env).flatten());
    let provider_cfg = match provider_config(
        provider_name,
        Some(&model),
        base_url,
        api_key_env,
        settings.provider.timeout_seconds,
        2,
        bookforge_core::ReasoningMode::Off,
        bookforge_core::RetryAfterPolicy::JitteredExponential,
        30,
        4,
        settings.provider.json_mode,
    ) {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::warn!(error = %err, "pilot editor skipped: provider config failed");
            return None;
        }
    };
    if cli_args.gemini_key_pool && provider_name == "gemini" {
        let keys = bookforge_llm::discover_gemini_keys_from_env();
        if keys.is_empty() {
            tracing::warn!("pilot editor skipped: --gemini-key-pool has no keys");
            return None;
        }
        let manager = bookforge_llm::KeyManagerV106::new(
            keys.len(),
            bookforge_llm::gemini_helium_pool_config(keys.len(), &model),
        );
        let mut providers = Vec::with_capacity(keys.len());
        for key in &keys {
            match OpenAiCompatibleProvider::new_with_cancel_and_proxy(
                provider_cfg.clone(),
                cancel_token.clone(),
                cli_args.gemini_proxy.as_deref(),
            ) {
                Ok(provider) => {
                    providers.push(provider.with_bearer_credential(Some(key.expose().to_string())))
                }
                Err(err) => {
                    tracing::warn!(error = %err, "pilot editor skipped: provider init failed");
                    return None;
                }
            }
        }
        let pool = bookforge_llm::MultiKeyProvider::new_shared(model, providers, manager);
        return Some(PilotEditor::MultiKey(pool));
    }
    match OpenAiCompatibleProvider::new_with_cancel_and_proxy(
        provider_cfg,
        cancel_token,
        cli_args.gemini_proxy.as_deref(),
    ) {
        Ok(provider) => Some(PilotEditor::OpenAi(provider)),
        Err(err) => {
            tracing::warn!(error = %err, "pilot editor skipped: provider init failed");
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_translation_with_store<P>(
    input: &PathBuf,
    config: &TranslationConfig,
    provider_args: &CliProviderArgs,
    cli_args: &TranslateArgs,
    settings: &ResolvedRunSettings,
    plan_application: Option<PlanApplication>,
    mut provider_run: ProviderRun<P>,
    progress: Arc<dyn bookforge_core::ProgressSink>,
    store: Option<JobStore>,
) -> Result<()>
where
    P: LlmProvider + Clone + crate::accounting::AttachAttemptObserver,
{
    let shared_gemini_manager = provider_run.gemini_manager.clone();
    let pilot_editor = provider_run.pilot_editor;
    let started = std::time::Instant::now();
    progress.emit(bookforge_core::ProgressEvent::StageStarted {
        stage: "read_epub".to_string(),
        timestamp_ms: bookforge_core::progress::now_ms(),
    });
    let (book, applied_plan) = match plan_application {
        Some(application) => (application.book, Some(application.applied_plan)),
        None => (read_book(input)?, None),
    };
    provider_run.prompt_version = bookforge_llm::draft_advice::prompt_version(
        settings.batch.enabled,
        config.source_language.as_deref(),
        book.metadata.language.as_deref(),
        &config.target_language,
    );
    progress.emit(bookforge_core::ProgressEvent::StageFinished {
        stage: "read_epub".to_string(),
        timestamp_ms: bookforge_core::progress::now_ms(),
    });

    progress.emit(bookforge_core::ProgressEvent::StageStarted {
        stage: "segmentation".to_string(),
        timestamp_ms: bookforge_core::progress::now_ms(),
    });
    let segments = build_segments(&book, &settings.segmentation)?;
    progress.emit(bookforge_core::ProgressEvent::SegmentationFinished {
        segment_count: segments.len(),
        timestamp_ms: bookforge_core::progress::now_ms(),
    });
    let store = match store {
        Some(store) => store,
        None => JobStore::open_default()?,
    };
    // Canonical open point: drain warn-on-open storage diagnostics once so
    // legacy unknown statuses / skipped hardening surface here, not just in
    // tests (taking clears the queue; re-draining later stays idempotent).
    for diagnostic in store.take_diagnostics() {
        tracing::warn!(surface = "translate", "{diagnostic}");
    }
    let effective_book_id: Option<String> = match cli_args.book_id.clone() {
        Some(id) => Some(id),
        None if cli_args.auto_bible => Some(
            crate::commands::bible::deterministic_book_id_for_file(input)?,
        ),
        None => None,
    };

    if cli_args.auto_bible {
        let bible_book_id = effective_book_id
            .as_deref()
            .expect("auto_bible resolves a deterministic book_id");
        let bible_source = config.source_language.as_deref().unwrap_or("auto");
        let existing_styles = store.list_style_sheets(
            Some(&config.target_language),
            Some(bookforge_core::GlossaryScopeKind::Book),
            Some(bible_book_id),
        )?;
        if existing_styles.is_empty() {
            progress.emit(bookforge_core::ProgressEvent::StageStarted {
                stage: "book_bible".to_string(),
                timestamp_ms: bookforge_core::progress::now_ms(),
            });
            let use_primary = cli_args.bible_provider.is_none() && cli_args.bible_model.is_none();
            let (bible_provider_name, bible_model) = if use_primary {
                (config.provider.clone(), provider_run.model.clone())
            } else {
                let provider_name = cli_args
                    .bible_provider
                    .as_deref()
                    .unwrap_or(&config.provider)
                    .to_string();
                let model = if let Some(model) = cli_args.bible_model.as_deref() {
                    model.to_string()
                } else if provider_name == config.provider {
                    provider_run.model.clone()
                } else if provider_name == "mock" {
                    "mock-identity".to_string()
                } else {
                    bookforge_core::providers::provider_defaults(&provider_name)
                        .and_then(|defaults| defaults.default_model)
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "--bible-provider {provider_name} requires --bible-model"
                            )
                        })?
                        .to_string()
                };
                (provider_name, model)
            };
            let bible_cfg = bookforge_llm::BookBibleConfig::new(
                config.source_language.clone(),
                &config.target_language,
                &bible_provider_name,
                &bible_model,
            );
            let bible_report = if use_primary {
                bookforge_llm::generate_book_bible(
                    provider_run.provider.clone(),
                    &book,
                    &bible_cfg,
                )
                .await
            } else if bible_provider_name == "mock" {
                let provider = MockProvider::new(mock_mode(&bible_model), &config.target_language)
                    .with_cancel(provider_run.cancel_token.clone());
                bookforge_llm::generate_book_bible(provider, &book, &bible_cfg).await
            } else {
                let bible_base_url = if cli_args.bible_base_url.is_some() {
                    cli_args.bible_base_url.clone()
                } else if bible_provider_name == config.provider {
                    provider_run.base_url.clone()
                } else {
                    None
                };
                let bible_api_key_env = if cli_args.bible_api_key_env.is_some() {
                    cli_args.bible_api_key_env.clone()
                } else if bible_provider_name == config.provider {
                    provider_run.api_key_env.clone()
                } else {
                    None
                };
                let cfg_wire = provider_config(
                    &bible_provider_name,
                    Some(&bible_model),
                    bible_base_url.as_deref(),
                    bible_api_key_env.as_deref(),
                    settings.provider.timeout_seconds,
                    2,
                    settings.provider.reasoning_mode,
                    bookforge_core::RetryAfterPolicy::JitteredExponential,
                    30,
                    4,
                    settings.provider.json_mode,
                )?;
                if cli_args.gemini_key_pool && bible_provider_name == "gemini" {
                    let keys = bookforge_llm::discover_gemini_keys_from_env();
                    if keys.is_empty() {
                        anyhow::bail!(
                            "--gemini-key-pool was set for --bible-provider gemini, but no GEMINI_API_KEYS or GEMINI_API_KEY* env vars were found"
                        );
                    }
                    let manager = bookforge_llm::KeyManagerV106::new(
                        keys.len(),
                        bookforge_llm::gemini_helium_pool_config(keys.len(), &bible_model),
                    );
                    let mut providers = Vec::with_capacity(keys.len());
                    for key in &keys {
                        providers.push(
                            OpenAiCompatibleProvider::new_with_cancel_and_proxy(
                                cfg_wire.clone(),
                                provider_run.cancel_token.clone(),
                                cli_args.gemini_proxy.as_deref(),
                            )?
                            .with_bearer_credential(Some(key.expose().to_string())),
                        );
                    }
                    let pool = bookforge_llm::MultiKeyProvider::new_shared(
                        bible_model.clone(),
                        providers,
                        manager,
                    );
                    bookforge_llm::generate_book_bible(pool, &book, &bible_cfg).await
                } else {
                    let provider = OpenAiCompatibleProvider::new_with_cancel_and_proxy(
                        cfg_wire,
                        provider_run.cancel_token.clone(),
                        cli_args.gemini_proxy.as_deref(),
                    )?;
                    bookforge_llm::generate_book_bible(provider, &book, &bible_cfg).await
                }
            }
            .map_err(|err| anyhow::anyhow!("auto Book Bible pass failed: {err}"))?;
            let saved = crate::commands::bible::apply_book_bible_to_store(
                &store,
                bookforge_core::GlossaryScopeKind::Book,
                Some(bible_book_id),
                bible_source,
                &config.target_language,
                &bible_report.proposal,
            )?;
            if human_stdout_enabled(cli_args.ui) {
                println!(
                    "Book Bible ({}): {} entities · {} glossary terms · style={}",
                    bible_book_id, saved.entities_saved, saved.glossary_saved, saved.style_saved
                );
            }
            progress.emit(bookforge_core::ProgressEvent::StageFinished {
                stage: "book_bible".to_string(),
                timestamp_ms: bookforge_core::progress::now_ms(),
            });
        }
    }

    let mut glossary = prepare_glossary_run_config(
        &store,
        &cli_args.glossary,
        config.source_language.as_deref(),
        &config.target_language,
        effective_book_id.as_deref(),
        cli_args.series_id.as_deref(),
        cli_args.glossary_format,
        cli_args.glossary_budget_tokens,
        cli_args.prompt_extra.clone(),
        &segments,
    )?;
    let glossary_rules = select_glossary_for_segments(
        &segments,
        &glossary.active_terms,
        cli_args.glossary_budget_tokens,
    )
    .rules_by_segment;
    // W2-04: `alsoby` sections get a concise instruction to localize every
    // listed book title consistently with the rest of the book.
    {
        let role_by_section: std::collections::HashMap<&str, bookforge_epub::reader::SectionRole> =
            book.sections
                .iter()
                .map(|section| {
                    (
                        section.id.0.as_str(),
                        bookforge_epub::reader::classify_section_role(
                            &section.href,
                            None,
                            section.title.as_deref(),
                        ),
                    )
                })
                .collect();
        const ALSOBY_HINT: &str = "Section role=alsoby: translate and localize every book title in this list of other books by the author, keeping each title identical to its renderings elsewhere in the book.";
        for segment in &segments {
            let role = role_by_section
                .get(segment.section_id.0.as_str())
                .copied()
                .unwrap_or(bookforge_epub::reader::SectionRole::Body);
            if role == bookforge_epub::reader::SectionRole::AlsoBy {
                glossary
                    .run_config
                    .guidance_by_segment
                    .entry(segment.id.0.clone())
                    .or_insert_with(|| ALSOBY_HINT.to_string());
            }
        }
    }
    let mut context_run_config = context_run_config_from_args(cli_args);
    let mut style = prepare_style_run_config(
        &store,
        &cli_args.style,
        &config.target_language,
        effective_book_id.as_deref(),
        cli_args.series_id.as_deref(),
        cli_args.genre.as_deref(),
        Some(crate::commands::author_style::Request {
            book: &book,
            path: input,
            source: config.source_language.as_deref(),
            options: &cli_args.author_style,
        }),
    )?;
    tracing::info!(mode = style.author_style.mode, "resolved author style");
    if bookforge_llm::is_russian_target(&config.target_language) && style.needs_scene_strict {
        context_run_config.strict = true;
    }
    let context_registry: Option<Arc<ContextRegistry>> = if context_run_config.enabled() {
        Some(Arc::new(ContextRegistry::new(&segments)))
    } else {
        None
    };
    let entities = prepare_entities_run_config(
        &store,
        &cli_args.entities,
        config.source_language.as_deref(),
        &config.target_language,
        effective_book_id.as_deref(),
        cli_args.series_id.as_deref(),
    )?;
    let job = store.create_job(CreateJob {
        input,
        output: &config.output,
        source_lang: config.source_language.as_deref(),
        target_lang: &config.target_language,
        provider: &config.provider,
        model: &provider_run.model,
        base_url: provider_run.base_url.as_deref(),
        api_key_env: provider_run.api_key_env.as_deref(),
        book_id: effective_book_id.as_deref(),
        series_id: cli_args.series_id.as_deref(),
    })?;
    if human_stdout_enabled(cli_args.ui) {
        println!("Job: {}", job.id);
    }
    crate::control::clear_job_control(&job.id)?;
    progress.emit(bookforge_core::ProgressEvent::JobCreated {
        job_id: job.id.clone(),
        input_path: input.display().to_string(),
        output_path: config.output.display().to_string(),
        timestamp_ms: bookforge_core::progress::now_ms(),
    });
    let cache_namespace = compute_cache_namespace(
        settings.segmentation.max_segment_tokens,
        settings.segmentation.context_tokens,
        settings.profile.namespace_str(),
        settings.batch.enabled,
        provider_run.prompt_version,
        &glossary.fingerprint,
        if style.run_config.is_some() {
            &style.fingerprint
        } else {
            ""
        },
        if entities.run_config.is_some() {
            &entities.fingerprint
        } else {
            ""
        },
    );
    let mut snapshot = persist_snapshot(
        &store,
        &job,
        input,
        &config.output,
        provider_args,
        cli_args,
        settings,
        provider_run.prompt_version,
        &cache_namespace,
        &glossary.fingerprint,
        &glossary.active_terms,
        &style.fingerprint,
        &style.rendered_block,
        style.run_config.as_ref().and_then(|run| run.sheet.as_ref()),
        &entities.fingerprint,
        &entities.rendered_block,
        &provider_run.model,
        provider_run.base_url.clone(),
        provider_run.api_key_env.clone(),
        applied_plan.as_ref(),
    )?;
    let rebuild_options = rebuild_options_from_snapshot(&snapshot);
    store.insert_segments(
        &job.id,
        &segments,
        provider_run.prompt_version,
        &config.provider,
        &provider_run.model,
        &cache_namespace,
    )?;
    let pause_signal = bookforge_llm::PauseSignal::new();
    let prior_ledger = store.job_attempt_ledger_summary(&job.id)?;
    let ledger = crate::accounting::JobLedgerHandle::new_with_budget(
        store.path().to_path_buf(),
        job.id.clone(),
        snapshot.budget.clone(),
        &prior_ledger,
        Some(pause_signal.clone()),
        progress.clone(),
    );
    let provider = provider_run
        .provider
        .attach_attempt_observer(ledger.observer(bookforge_llm::AttemptPhase::Primary));
    // STYLE-07: one cheap pre-flight idiom/allusion radar pass whose cards are
    // injected only into the segments that contain the matched term.
    if cli_args.ru_full
        && config.provider != "mock"
        && bookforge_llm::is_russian_target(&config.target_language)
        && let Some(report) = bookforge_llm::idiom_radar::scan_radar_from_blocks(&book.blocks)
        && !report.hits.is_empty()
    {
        let mut cards = bookforge_llm::idiom_radar::calibrate_radar_cards(&provider, &report).await;
        if let Some(sheet) = style.run_config.as_ref().and_then(|run| run.sheet.as_ref()) {
            cards.retain(|item| {
                !sheet
                    .wordplay_and_allusions
                    .iter()
                    .any(|card| card.source.eq_ignore_ascii_case(&item.term))
            });
        }
        let hints = bookforge_llm::idiom_radar::radar_hints_by_segment(&segments, &cards);
        if !hints.is_empty() {
            let total = hints.len();
            glossary.run_config.radar_hints_by_segment = hints;
            progress.emit(bookforge_core::ProgressEvent::Warning {
                kind: "idiom_allusion_radar".to_string(),
                message: format!(
                    "idiom/allusion radar attached cards to {total} segment(s) from {} hit(s)",
                    report.hits.len()
                ),
                timestamp_ms: bookforge_core::progress::now_ms(),
            });
        }
    }
    // STYLE-08: pilot calibration before segments 2..N. One draft pass plus
    // one editor (Helium) call; resulting `EN → Было → Стало` anchors are
    // appended once to the static system style block to keep caching.
    if let Some(editor) = pilot_editor.as_ref()
        && let Some(style_run) = style.run_config.as_ref()
    {
        let sources =
            bookforge_llm::pilot::select_pilot_sources(&segments, style_run.sheet.as_ref());
        if !sources.is_empty() {
            match bookforge_llm::pilot::pilot_calibrate(
                &provider,
                editor,
                &sources,
                &style.rendered_block,
            )
            .await
            {
                Ok(anchors) => {
                    let block = bookforge_llm::pilot::build_voice_anchors_block(&anchors, 2_400);
                    if !block.is_empty() {
                        bookforge_llm::pilot::append_voice_anchors(
                            &mut style.rendered_block,
                            &block,
                        );
                        if let Some(run) = style.run_config.as_mut() {
                            bookforge_llm::pilot::append_voice_anchors(
                                &mut run.rendered_block,
                                &block,
                            );
                        }
                        progress.emit(bookforge_core::ProgressEvent::Warning {
                            kind: "pilot_calibrate".to_string(),
                            message: format!(
                                "pilot calibration added {} voice anchor(s) to the static system block",
                                anchors.len()
                            ),
                            timestamp_ms: bookforge_core::progress::now_ms(),
                        });
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        job_id = %job.id,
                        error = %err,
                        "pilot calibration skipped after provider error"
                    );
                }
            }
        }
    }
    let control_watcher = crate::control::ControlFileWatcher::spawn_with_stop_cancel(
        store.path().to_path_buf(),
        job.id.clone(),
        progress.clone(),
        pause_signal.clone(),
        provider_run.cancel_token.clone(),
        crate::control::ControlBaseline {
            settings: settings.clone(),
            qa: cli_args.qa,
            validate_output: cli_args.validate_output,
        },
    )?;
    let job_runtime_settings = control_watcher.job_runtime_settings();
    let run_config = TranslationRunConfig {
        source_language: config.source_language.clone(),
        target_language: config.target_language.clone(),
        provider: config.provider.clone(),
        model: provider_run.model.clone(),
        prompt_version: provider_run.prompt_version.to_string(),
        temperature: bookforge_llm::default_temperature_for_target(
            &config.target_language,
            style.genre,
        )
        .unwrap_or(0.2),
        scheduler: settings.scheduler.clone(),
        profile: settings.profile,
        model_context_tokens: provider_run.model_context_tokens,
        max_output_tokens: provider_run.max_output_tokens,
        batch_max_output_tokens: provider_run.batch_max_output_tokens,
        compact_prompts: provider_run.compact_prompts,
        glossary: glossary.run_config.clone(),
        context: context_run_config,
        context_registry: context_registry.clone(),
        style: style.run_config.clone(),
        entities: entities.run_config.clone(),
        pause_signal: Some(pause_signal.clone()),
        runtime_settings: Some(control_watcher.runtime_settings()),
    };
    let mut translations = if cli_args.no_cache {
        Vec::new()
    } else {
        apply_cached_translations(
            &segments,
            &segments,
            CacheContext {
                store: &store,
                job_id: &job.id,
                prompt_version: provider_run.prompt_version,
                provider: &config.provider,
                model: &provider_run.model,
                source_lang: config.source_language.as_deref(),
                target_lang: &config.target_language,
                cache_namespace: &cache_namespace,
            },
        )?
    };
    let pending_segments = pending_segments_for_job(&store, &job.id, &segments)?;
    progress.emit(bookforge_core::ProgressEvent::CacheScanFinished {
        hits: translations.len(),
        misses: pending_segments.len(),
        timestamp_ms: bookforge_core::progress::now_ms(),
    });
    prepopulate_context_registry(context_registry.as_ref(), &segments, &translations);
    let telemetry = Arc::new(TelemetryLog::new());
    let fresh_translations = run_checkpointed_translation_instrumented(
        provider.clone(),
        &pending_segments,
        &run_config,
        settings,
        CheckpointRunContext {
            store: &store,
            job_id: &job.id,
            provider: &config.provider,
            model: &provider_run.model,
            prompt_version: provider_run.prompt_version,
        },
        progress.clone(),
        settings.batch.enabled,
        telemetry.clone(),
        &glossary_rules,
        human_stdout_enabled(cli_args.ui),
    )
    .await?;
    if let Some(reason) = ledger.budget_exceeded_reason() {
        crate::accounting::finalize_budget_exceeded_stop(
            &store,
            &job.id,
            &reason,
            human_stdout_enabled(cli_args.ui),
        )?;
        return Ok(());
    }
    if job_was_stopped(&store, &job.id)? {
        print_stopped_resume_hint(&job.id, human_stdout_enabled(cli_args.ui));
        return Ok(());
    }
    translations.extend(fresh_translations);

    finish_translation_pipeline(
        &provider,
        &ledger,
        &provider_run.cancel_token,
        cli_args,
        &segments,
        &mut translations,
        &store,
        &job,
        provider_run.prompt_version,
        settings,
        &run_config,
        config,
        &rebuild_options,
        &book,
        progress.clone(),
        started,
        &mut snapshot,
        &job_runtime_settings,
        telemetry.as_ref(),
        &glossary_rules,
        shared_gemini_manager.as_ref(),
    )
    .await
    .inspect_err(|error| {
        // Hard finalize failures (rebuild, validation, fallback
        // misconfiguration) must not leave the job stuck in "running"
        // forever; only doctor/dashboard would otherwise hint at the truth.
        mark_run_failed_on_error(&store, &job.id, error);
    })?;

    if telemetry.has_glossary_entries() {
        let summary = telemetry.glossary_summary();
        tracing::info!(target: "bookforge::telemetry", "{summary}");
        if human_stdout_enabled(cli_args.ui) {
            eprintln!("{summary}");
        }
    }

    if provider_run.cancel_token.is_cancelled() && !job_was_stopped(&store, &job.id)? {
        let _ = store.mark_job_interrupted(&job.id);
        if human_stdout_enabled(cli_args.ui) {
            eprintln!();
            eprintln!("Interrupted by user.");
            eprintln!("Your progress has been saved to job: {}", job.id);
            eprintln!();
            eprintln!("Resume with:");
            eprintln!("  bookforge resume {}", job.id);
        }
        // UI-21: a user interruption is reported as 130 (128+SIGINT), not a
        // silent success — progress is saved, but the run did not finish.
        crate::exit_code::request(crate::exit_code::INTERRUPTED);
        return Ok(());
    }

    Ok(())
}

#[cfg(test)]
mod ru_full_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn ru_full_expands_expected_stages_without_overriding_explicit_modes() {
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: TranslateArgs,
        }
        let mut parsed =
            Wrapper::parse_from(["test", "book.epub", "--target", "ru", "--ru-full"]).args;
        apply_ru_full_preset(&mut parsed);
        assert!(parsed.auto_bible);
        assert_eq!(parsed.qa, QaMode::Off);
        assert_eq!(parsed.double_check, DoubleCheckMode::Off);
        assert!(!parsed.auto_correct);
        assert!(parsed.validate_output);

        let mut custom = Wrapper::parse_from([
            "test",
            "book.epub",
            "--target",
            "ru",
            "--ru-full",
            "--qa",
            "suspicious",
            "--double-check",
            "semantic",
            "--auto-correct",
        ])
        .args;
        apply_ru_full_preset(&mut custom);
        assert_eq!(custom.qa, QaMode::Suspicious);
        assert_eq!(custom.double_check, DoubleCheckMode::Semantic);
        assert!(custom.auto_correct);
    }

    #[test]
    fn ru_full_rejects_non_russian_target_with_clear_reason() {
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: TranslateArgs,
        }
        let mut parsed =
            Wrapper::parse_from(["test", "book.epub", "--target", "fr", "--ru-full"]).args;
        apply_ru_full_preset(&mut parsed);
        let error = validate_ru_full_target(&parsed).expect_err("fr must be rejected");
        let message = error.to_string();
        assert!(
            message.contains("--ru-full requires a Russian target"),
            "{message}"
        );
        assert!(message.contains("fr"), "{message}");
    }
}
