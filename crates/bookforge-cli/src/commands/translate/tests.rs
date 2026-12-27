use super::*;
use bookforge_core::{
    ir::{BlockId, SectionId},
    segment::{
        BlockTranslation, SegmentBlock, SegmentConstraints, SegmentContext, SegmentId,
        SegmentMetadata, SegmentSource, SegmentTextRun,
    },
};
use std::{
    fs,
    io::Write,
    sync::Mutex,
    time::{Duration, SystemTime},
};

#[derive(Default)]
struct RecordingProgressSink {
    events: Mutex<Vec<bookforge_core::ProgressEvent>>,
}

impl bookforge_core::ProgressSink for RecordingProgressSink {
    fn emit(&self, event: bookforge_core::ProgressEvent) {
        self.events.lock().unwrap().push(event);
    }
}

const OPENAI_SCENARIO_ATTEMPTS: usize = 5;
const OPENAI_SCENARIO_SETTLE_DELAY: Duration = Duration::from_millis(150);

/// Windows loopback connections are intermittently reset under heavy thread
/// churn (observed ~10% of fresh connections on a 12-core box under CPU
/// saturation, independent of harness behavior). These resets are
/// environmental, so transport-level failures get whole-scenario retries
/// before the test treats them as a real regression.
fn is_transient_transport_error(error: &anyhow::Error) -> bool {
    let detail = format!("{error:#}").to_ascii_lowercase();
    detail.contains("connection reset")
        || detail.contains("forcibly closed")
        || detail.contains("10054")
        || detail.contains("broken pipe")
        || detail.contains("10038")
        || detail.contains("error decoding response body")
}

#[test]
fn toki_pona_text_only_retry_guidance_downgrades_only_the_targeted_batch() {
    let mut retry_segment = segment("retry_seg", 0);
    retry_segment.source.blocks[0].text = "<m1>Source</m1>".to_string();
    retry_segment.source.text = retry_segment.source.blocks[0].text.clone();
    let batch_config = bookforge_core::config::BatchConfig {
        enabled: true,
        target_tokens: 400,
        max_items: 4,
        adaptive_sizing: false,
        split_on_json_failure: true,
        repair_invalid_items: true,
    };
    let mut batches =
        build_translation_batches(&[retry_segment], &batch_config, TranslationProfile::V1Fast);
    assert_eq!(batches[0].mode, BatchMode::MarkerSafe);

    let mut config = TranslationRunConfig {
        source_language: Some("Italian".to_string()),
        target_language: "Toki Pona".to_string(),
        provider: "mock".to_string(),
        model: "mock".to_string(),
        prompt_version: "v1".to_string(),
        temperature: 0.2,
        scheduler: SchedulerConfig::default(),
        profile: TranslationProfile::V1Fast,
        model_context_tokens: None,
        max_output_tokens: None,
        batch_max_output_tokens: None,
        compact_prompts: true,
        glossary: GlossaryRunConfig::default(),
        context: ContextRunConfig::default(),
        context_registry: None,
        style: None,
        entities: None,
        pause_signal: None,
        runtime_settings: None,
    };
    config.glossary.guidance_by_segment.insert(
        "retry_seg".to_string(),
        "[bookforge:text-only] preserve meaning over inline formatting".to_string(),
    );

    apply_text_only_retry_guidance(&mut batches, &config);

    assert_eq!(batches[0].mode, BatchMode::TurboTextOnly);
    assert!(batches[0].items[0].source_text.contains("m1"));
    assert_eq!(batches[0].items[0].required_markers, ["m1"]);
}

#[tokio::test]
async fn scheduler_guard_preserves_completed_segments_on_run_level_error() {
    let db_path = temp_path("jobs.sqlite");
    let input_path = temp_path("input.epub");
    fs::write(&input_path, b"epub bytes").expect("input fixture should be writable");

    let store = JobStore::open(&db_path).expect("store should open");
    let job = store
        .create_job(CreateJob {
            input: &input_path,
            output: &temp_path("output.epub"),
            source_lang: Some("English"),
            target_lang: "Italian",
            provider: "mock",
            model: "mock-prefix",
            base_url: None,
            api_key_env: None,
            book_id: None,
            series_id: None,
        })
        .expect("job should be created");
    let segments = vec![segment("seg_a", 0), segment("seg_b", 1)];
    store
        .insert_segments(&job.id, &segments, "v1", "mock", "mock-prefix", "test_ns")
        .expect("segments should insert");
    store
        .save_translation(bookforge_store::SaveTranslation {
            job_id: &job.id,
            segment_id: "seg_a",
            translated_text: "Gia fatto",
            blocks: &[],
            input_tokens: Some(1),
            input_cached_tokens: Some(0),
            output_tokens: Some(2),
            tokens_estimated: false,
            provider: "mock",
            model: "mock-prefix",
            prompt_version: "v1",
        })
        .expect("completed segment should save");
    let config = TranslationRunConfig {
        source_language: Some("English".to_string()),
        target_language: "Italian".to_string(),
        provider: "mock".to_string(),
        model: "mock-prefix".to_string(),
        prompt_version: "v1".to_string(),
        temperature: 0.2,
        scheduler: SchedulerConfig {
            concurrency: 0,
            max_attempts: 1,
        },
        profile: TranslationProfile::Balanced,
        model_context_tokens: None,
        max_output_tokens: None,
        batch_max_output_tokens: None,
        compact_prompts: false,
        glossary: GlossaryRunConfig::default(),
        context: ContextRunConfig::default(),
        context_registry: None,
        style: None,
        entities: None,
        pause_signal: None,
        runtime_settings: None,
    };

    let error = translate_with_scheduler_guard(
        MockProvider::new(MockMode::PrefixTarget, "Italian"),
        &store,
        &job.id,
        &segments,
        &config,
    )
    .await
    .expect_err("zero concurrency is a scheduler-level error");

    assert!(
        error
            .to_string()
            .contains("before producing per-segment results")
    );
    let summary = store
        .summary(&job.id)
        .expect("summary should load")
        .expect("job should exist");
    assert_eq!(summary.failed, 1);
    assert_eq!(summary.succeeded, 1);

    let _ = fs::remove_file(db_path);
    let _ = fs::remove_file(input_path);
}

#[tokio::test]
async fn mock_and_openai_entry_points_share_events_and_artifacts() {
    let temp = tempfile::tempdir().expect("temp dir should be created");
    let input = temp.path().join("input.epub");
    build_translation_fixture(&input);
    let mock_output = temp.path().join("mock.epub");
    let mock_store_path = temp.path().join("mock.sqlite");

    let mut settings = TranslationProfile::V1Fast.resolve();
    settings.batch.enabled = false;
    settings.scheduler.concurrency = 1;
    settings.scheduler.max_attempts = 1;
    settings.provider.provider_max_attempts = 1;
    settings.provider.json_mode = bookforge_core::JsonMode::PromptOnly;

    let mut mock_args = translate_args_with_preset(None);
    mock_args.input = input.clone();
    mock_args.out = Some(mock_output.clone());
    mock_args.language.target = "English".to_string();
    mock_args.provider.provider = "mock".to_string();
    mock_args.provider.model = Some("mock-prefix-target".to_string());
    let mock_config = TranslationConfig {
        source_language: Some("English".to_string()),
        target_language: "English".to_string(),
        provider: "mock".to_string(),
        model: Some("mock-prefix-target".to_string()),
        concurrency: 1,
        max_attempts: 1,
        output: mock_output.clone(),
    };
    let mock_progress = Arc::new(RecordingProgressSink::default());
    orchestration::run_mock_translation_with_store(
        &input,
        &mock_config,
        &mock_args.provider,
        &mock_args,
        &settings,
        None,
        &tokio_util::sync::CancellationToken::new(),
        mock_progress.clone(),
        Some(JobStore::open(&mock_store_path).unwrap()),
    )
    .await
    .expect("mock entry point should finish");

    // Every attempt owns a fresh server port, store, output EPUB, and event
    // sink so a retried scenario cannot leak artifacts from a failed attempt
    // into the assertions below.
    let mut last_failure = String::from("no OpenAI-compatible scenario output was produced");
    let mut attempt_outcome = None;
    for attempt_index in 0..OPENAI_SCENARIO_ATTEMPTS {
        if attempt_index > 0 {
            tokio::time::sleep(OPENAI_SCENARIO_SETTLE_DELAY).await;
        }
        let openai_store_path = temp.path().join(format!("openai-{attempt_index}.sqlite"));
        let openai_output = temp.path().join(format!("openai-{attempt_index}.epub"));
        let openai_progress = Arc::new(RecordingProgressSink::default());
        let (base_url, server) = spawn_openai_prefix_server().await;
        let mut openai_args = translate_args_with_preset(None);
        openai_args.input = input.clone();
        openai_args.out = Some(openai_output.clone());
        openai_args.language.target = "English".to_string();
        openai_args.provider.provider = "openai-compatible".to_string();
        openai_args.provider.model = Some("test-model".to_string());
        openai_args.provider.base_url = Some(base_url);
        openai_args.provider.api_key_env = Some("OLLAMA_API_KEY".to_string());
        let openai_config = TranslationConfig {
            source_language: Some("English".to_string()),
            target_language: "English".to_string(),
            provider: "openai-compatible".to_string(),
            model: Some("test-model".to_string()),
            concurrency: 1,
            max_attempts: 1,
            output: openai_output.clone(),
        };
        let result = orchestration::run_openai_compatible_translation_with_store(
            &input,
            &openai_config,
            &openai_args.provider,
            &openai_args,
            &settings,
            None,
            &tokio_util::sync::CancellationToken::new(),
            openai_progress.clone(),
            Some(JobStore::open(&openai_store_path).unwrap()),
        )
        .await;
        server.abort();

        match result {
            Ok(()) => {
                attempt_outcome = Some((openai_progress, openai_store_path, openai_output));
                break;
            }
            Err(error) if is_transient_transport_error(&error) => {
                last_failure =
                    format!("transient loopback failure on attempt {attempt_index}: {error:#}");
            }
            Err(error) => panic!("OpenAI-compatible entry point should finish: {error:#}"),
        }
    }
    let Some((openai_progress, openai_store_path, openai_output)) = attempt_outcome else {
        panic!(
            "OpenAI-compatible scenario kept failing on transient transport errors: {last_failure}"
        );
    };
    let openai_job_id = openai_progress
        .events
        .lock()
        .unwrap()
        .iter()
        .find_map(|event| match event {
            bookforge_core::ProgressEvent::JobCreated { job_id, .. } => Some(job_id.clone()),
            _ => None,
        })
        .unwrap();
    let openai_records = JobStore::open(&openai_store_path)
        .unwrap()
        .segment_records(&openai_job_id)
        .unwrap();
    assert!(
        openai_records.iter().all(|record| record.error.is_none()),
        "OpenAI-compatible stub should produce valid translations: {openai_records:?}"
    );

    assert_eq!(
        fs::read(mock_output).unwrap(),
        fs::read(openai_output).unwrap(),
        "provider construction must not change the rebuilt EPUB"
    );

    let mock_events = progress_event_kinds(&mock_progress.events.lock().unwrap());
    let openai_events = progress_event_kinds(&openai_progress.events.lock().unwrap())
        .into_iter()
        .filter(|kind| kind != "RuntimeConfigResolved")
        .collect::<Vec<_>>();

    // The checkpoint writer is a separate actor so the hot path never blocks on
    // SQLite, which means `CheckpointQueued` and `CheckpointFlushed` interleave
    // nondeterministically with the scheduler's own events. Asserting a total
    // order over them encodes an invariant the system deliberately does not
    // have, and fails intermittently under different scheduling. Compare the
    // full multiset — so no event can be silently lost or duplicated — and the
    // order of everything else.
    fn kind_counts(kinds: &[String]) -> std::collections::BTreeMap<&str, usize> {
        let mut counts = std::collections::BTreeMap::new();
        for kind in kinds {
            *counts.entry(kind.as_str()).or_insert(0) += 1;
        }
        counts
    }
    assert_eq!(
        kind_counts(&mock_events),
        kind_counts(&openai_events),
        "both entry points must emit the same events; the only intentional \
         difference is runtime provider resolution"
    );

    const CHECKPOINT_ACTOR_EVENTS: [&str; 2] = ["CheckpointQueued", "CheckpointFlushed"];
    let ordered = |kinds: &[String]| {
        kinds
            .iter()
            .filter(|kind| !CHECKPOINT_ACTOR_EVENTS.contains(&kind.as_str()))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ordered(&mock_events),
        ordered(&openai_events),
        "the deterministic event sequence must match between entry points"
    );
}

#[tokio::test]
async fn fallback_pass_honors_stop_control_file() {
    let db_path = temp_path("fallback_stop.sqlite");
    let input_path = temp_path("fallback_stop_input.epub");
    let output_path = temp_path("fallback_stop_output.epub");
    let control_path = temp_path("fallback_stop_control");
    fs::write(&input_path, b"epub bytes").expect("input fixture should be writable");
    bookforge_core::write_control_file(&control_path, bookforge_core::ControlCommand::Stop)
        .expect("stop control should write");

    let store = JobStore::open(&db_path).expect("store should open");
    let job = store
        .create_job(CreateJob {
            input: &input_path,
            output: &output_path,
            source_lang: Some("English"),
            target_lang: "Italian",
            provider: "openai-compatible",
            model: "primary-model",
            base_url: Some("https://127.0.0.1:9/v1"),
            api_key_env: Some("OPENAI_API_KEY"),
            book_id: None,
            series_id: None,
        })
        .expect("job should be created");
    let segments = vec![segment("seg_fallback", 0)];
    store
        .insert_segments(
            &job.id,
            &segments,
            "v1",
            "openai-compatible",
            "primary-model",
            "test_ns",
        )
        .expect("segments should insert");
    let translations = vec![translation_for(
        &segments[0],
        "failed before fallback",
        "failed",
        SegmentStatus::Failed,
    )];
    let mut args = translate_args_with_preset(None);
    args.fallback_provider = Some("openai-compatible".to_string());
    args.fallback_model = Some("fallback-model".to_string());
    args.fallback_base_url = Some("https://127.0.0.1:9/v1".to_string());
    args.fallback_api_key_env = Some("OPENAI_API_KEY".to_string());

    let mut settings = TranslationProfile::V1Fast.resolve();
    settings.provider.timeout_seconds = 1;
    settings.provider.provider_max_attempts = 1;
    let fallback_config = FallbackPassConfig {
        provider: args.fallback_provider.clone().unwrap(),
        model: args.fallback_model.clone().unwrap(),
        base_url: args.fallback_base_url.clone(),
        api_key_env: args.fallback_api_key_env.clone(),
        scope: args.fallback_only,
    };
    let run_config = TranslationRunConfig {
        source_language: Some("English".to_string()),
        target_language: "Italian".to_string(),
        provider: "openai-compatible".to_string(),
        model: "primary-model".to_string(),
        prompt_version: "v1".to_string(),
        temperature: 0.2,
        scheduler: SchedulerConfig {
            concurrency: 1,
            max_attempts: 1,
        },
        profile: settings.profile,
        model_context_tokens: None,
        max_output_tokens: None,
        batch_max_output_tokens: None,
        compact_prompts: false,
        glossary: GlossaryRunConfig::default(),
        context: ContextRunConfig::default(),
        context_registry: None,
        style: None,
        entities: None,
        pause_signal: None,
        runtime_settings: None,
    };
    let mut control = crate::control::ControlFilePoller::new_with_path(
        &store,
        &job.id,
        control_path.clone(),
        Arc::new(NullProgressSink),
    );
    let result = run_fallback_pass(
        &tokio_util::sync::CancellationToken::new(),
        Some(&fallback_config),
        &segments,
        translations,
        &store,
        &job.id,
        "v1",
        &settings,
        &run_config,
        Some(&mut control),
        Arc::new(NullProgressSink),
        None,
        false,
    )
    .await
    .expect("fallback should stop before provider request");

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].status, SegmentStatus::Failed);
    assert_eq!(
        store.get_job(&job.id).unwrap().unwrap().status,
        "stopped",
        "fallback stop control should mark the job stopped"
    );

    let _ = fs::remove_file(db_path);
    let _ = fs::remove_file(input_path);
    let _ = fs::remove_file(output_path);
    let _ = fs::remove_file(control_path);
}

#[test]
fn mark_job_finished_keeps_queued_segments_needs_review() {
    let db_path = temp_path("queued_finish.sqlite");
    let input_path = temp_path("queued_finish_input.epub");
    fs::write(&input_path, b"epub bytes").expect("input fixture should be writable");

    let store = JobStore::open(&db_path).expect("store should open");
    let job = store
        .create_job(CreateJob {
            input: &input_path,
            output: &temp_path("queued_finish_output.epub"),
            source_lang: Some("English"),
            target_lang: "Italian",
            provider: "mock",
            model: "mock-prefix",
            base_url: None,
            api_key_env: None,
            book_id: None,
            series_id: None,
        })
        .expect("job should be created");
    let segments = vec![segment("seg_a", 0), segment("seg_b", 1)];
    store
        .insert_segments(&job.id, &segments, "v1", "mock", "mock-prefix", "test_ns")
        .expect("segments should insert");
    let translation = translation_for(
        &segments[0],
        "Gia fatto",
        "translate_segment",
        SegmentStatus::Succeeded,
    );
    store
        .save_translation(bookforge_store::SaveTranslation {
            job_id: &job.id,
            segment_id: &translation.segment_id.0,
            translated_text: &translation.joined_text(),
            blocks: &translation.blocks,
            input_tokens: Some(1),
            input_cached_tokens: Some(0),
            output_tokens: Some(2),
            tokens_estimated: false,
            provider: "mock",
            model: "mock-prefix",
            prompt_version: "v1",
        })
        .expect("completed segment should save");

    assert!(mark_job_finished(&store, &job.id, &[translation]).expect("job finish should succeed"));

    let job = store
        .get_job(&job.id)
        .expect("job should load")
        .expect("job should exist");
    assert_eq!(job.status, "needs_review");

    let _ = fs::remove_file(db_path);
    let _ = fs::remove_file(input_path);
}

#[test]
fn output_rebuild_failure_marks_job_failed_without_discarding_checkpoints() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("source.epub");
    build_translation_fixture(&input);
    let book = bookforge_epub::read_epub(&input).unwrap();
    let segments = bookforge_core::segment::build_segments(
        &book,
        &TranslationProfile::Safe.resolve().segmentation,
    )
    .unwrap();
    // The parent directory does not exist, so the rebuild must fail.
    let output = temp.path().join("missing-parent/output.epub");
    let store = JobStore::open(temp.path().join("jobs.sqlite")).unwrap();
    let job = store
        .create_job(CreateJob {
            input: &input,
            output: &output,
            source_lang: Some("English"),
            target_lang: "Italian",
            provider: "mock",
            model: "mock-identity",
            base_url: None,
            api_key_env: None,
            book_id: None,
            series_id: None,
        })
        .unwrap();
    store
        .insert_segments(&job.id, &segments, "v2", "mock", "mock-identity", "test")
        .unwrap();
    for segment in &segments {
        let blocks = segment
            .source
            .blocks
            .iter()
            .map(|block| BlockTranslation {
                block_id: block.block_id.clone(),
                text: block.text.clone(),
            })
            .collect::<Vec<_>>();
        store
            .save_translation(SaveTranslation {
                job_id: &job.id,
                segment_id: &segment.id.0,
                translated_text: &segment.source.text,
                blocks: &blocks,
                provider: "mock",
                model: "mock-identity",
                prompt_version: "v2",
                input_tokens: None,
                input_cached_tokens: None,
                output_tokens: None,
                tokens_estimated: false,
            })
            .unwrap();
    }
    store.mark_job_succeeded(&job.id).unwrap();

    let result = reporting::rebuild_epub_for_job(
        &store,
        &job,
        &book,
        &[],
        &output,
        &bookforge_epub::RebuildOptions::default(),
    );

    assert!(result.is_err());
    assert_eq!(store.get_job(&job.id).unwrap().unwrap().status, "failed");
    assert_eq!(
        store.summary(&job.id).unwrap().unwrap().succeeded,
        segments.len()
    );
    assert!(!output.exists());
}

#[test]
fn glossary_file_is_selected_for_matching_segment() {
    let db_path = temp_path("glossary_prepare.sqlite");
    let glossary_path = temp_path("glossary.toml");
    fs::write(
        &glossary_path,
        r#"
[meta]
schema_version = 1
source_language = "English"
target_language = "Italian"

[meta.scope]
kind = "book"
id = "fellowship"

[[term]]
source = "Aragorn"
target = "Aragorn"
category = "person"
case_sensitive = true
"#,
    )
    .expect("glossary fixture should write");
    let store = JobStore::open(&db_path).expect("store should open");
    let mut segment = segment("seg_a", 0);
    segment.source.text = "Aragorn entered the room.".to_string();
    segment.source.blocks[0].text = segment.source.text.clone();

    let prepared = prepare_glossary_run_config(
        &store,
        std::slice::from_ref(&glossary_path),
        Some("English"),
        "Italian",
        Some("fellowship"),
        None,
        GlossaryFormat::Json,
        800,
        None,
        &[segment],
    )
    .expect("glossary should prepare");

    let entries = &prepared.run_config.entries_by_segment["seg_a"];
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].source, "Aragorn");
    assert_eq!(entries[0].target, "Aragorn");

    let _ = fs::remove_file(db_path);
    let _ = fs::remove_file(glossary_path);
}

#[test]
fn persisted_glossary_is_selected_when_source_is_auto() {
    let db_path = temp_path("glossary_auto_source.sqlite");
    let store = JobStore::open(&db_path).expect("store should open");
    store
        .upsert_glossary_terms(&[GlossaryTerm {
            id: None,
            scope_kind: bookforge_core::GlossaryScopeKind::Book,
            scope_id: Some("fellowship".to_string()),
            source_text: "Aragorn".to_string(),
            target_text: "Aragorn".to_string(),
            category: bookforge_core::GlossaryCategory::Person,
            notes: None,
            case_sensitive: true,
            always_active: false,
            status: bookforge_core::GlossaryStatus::UserSeeded,
            source_language: "English".to_string(),
            target_language: "Italian".to_string(),
            source_count: 0,
        }])
        .expect("persisted glossary should insert");
    let mut segment = segment("seg_auto", 0);
    segment.source.text = "Aragorn entered the room.".to_string();
    segment.source.blocks[0].text = segment.source.text.clone();

    let prepared = prepare_glossary_run_config(
        &store,
        &[],
        None,
        "Italian",
        Some("fellowship"),
        None,
        GlossaryFormat::Json,
        800,
        None,
        &[segment],
    )
    .expect("glossary should prepare without explicit source");

    let entries = &prepared.run_config.entries_by_segment["seg_auto"];
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].source, "Aragorn");
    assert_eq!(entries[0].target, "Aragorn");

    let _ = fs::remove_file(db_path);
}

#[test]
fn toki_pona_translation_automatically_activates_built_in_style() {
    let db_path = temp_path("toki_pona_style.sqlite");
    let store = JobStore::open(&db_path).expect("store should open");

    let prepared = prepare_style_run_config(&store, &[], "Toki Pona", None, None, None, None)
        .expect("Toki Pona style should prepare");

    let run_config = prepared
        .run_config
        .expect("built-in style should be active");
    assert!(run_config.rendered_block.contains("Toki Pona grammar"));
    assert!(
        run_config
            .rendered_block
            .contains("Preserve every claim and logical relation")
    );
    assert_eq!(run_config.fingerprint, prepared.fingerprint);

    let _ = fs::remove_file(db_path);
}

#[test]
fn ru_genre_nonfiction_selects_nonfiction_builtin_without_style() {
    let db_path = temp_path("ru_genre_style.sqlite");
    let store = JobStore::open(&db_path).expect("store should open");
    let prepared =
        prepare_style_run_config(&store, &[], "Russian", None, None, Some("nonfiction"), None)
            .expect("ru built-in style should prepare");
    assert_eq!(
        prepared.genre,
        Some(bookforge_core::style::BookGenre::Nonfiction)
    );
    let addendum =
        bookforge_llm::russian_system_addendum_for_genre(&prepared.rendered_block, prepared.genre);
    assert!(addendum.contains("GENRE: NONFICTION"));
    assert!(!addendum.contains("GENRE: FICTION"));
    assert!(prepared.rendered_block.contains("Genre: nonfiction."));
    let _ = fs::remove_file(db_path);
}

#[test]
fn ru_live_entities_render_with_russian_past_tense_examples() {
    let db_path = temp_path("ru_entities.sqlite");
    let store = JobStore::open(&db_path).expect("store should open");
    store
        .upsert_entities(&[
            bookforge_store::NewEntity {
                scope_kind: bookforge_core::GlossaryScopeKind::Book,
                scope_id: Some("book1"),
                source_name: "Ann",
                target_name: "Анна",
                gender_target: Some(bookforge_core::EntityGender::Feminine),
                role: None,
                notes: None,
                source_language: "English",
                target_language: "Russian",
            },
            bookforge_store::NewEntity {
                scope_kind: bookforge_core::GlossaryScopeKind::Book,
                scope_id: Some("book1"),
                source_name: "Bob",
                target_name: "Боб",
                gender_target: Some(bookforge_core::EntityGender::Masculine),
                role: None,
                notes: None,
                source_language: "English",
                target_language: "Russian",
            },
            bookforge_store::NewEntity {
                scope_kind: bookforge_core::GlossaryScopeKind::Book,
                scope_id: Some("book1"),
                source_name: "Sam",
                target_name: "Сэм",
                gender_target: Some(bookforge_core::EntityGender::PluralNonBinary),
                role: None,
                notes: None,
                source_language: "English",
                target_language: "Russian",
            },
        ])
        .expect("entities insert");
    let prepared =
        prepare_entities_run_config(&store, &[], Some("English"), "Russian", Some("book1"), None)
            .expect("entities prepare");
    assert!(prepared.rendered_block.contains("- Анна — она (сказала)"));
    assert!(prepared.rendered_block.contains("- Боб — он (сказал)"));
    assert!(prepared.rendered_block.contains("- Сэм — они (сказали)"));
    assert!(!prepared.rendered_block.contains(": feminine"));
    let _ = fs::remove_file(db_path);
}

#[test]
fn glossary_format_changes_cache_fingerprint() {
    let term = GlossaryTerm {
        id: Some(1),
        scope_kind: bookforge_core::GlossaryScopeKind::Book,
        scope_id: Some("fellowship".to_string()),
        source_text: "Aragorn".to_string(),
        target_text: "Aragorn".to_string(),
        category: bookforge_core::GlossaryCategory::Person,
        notes: None,
        case_sensitive: true,
        always_active: false,
        status: bookforge_core::GlossaryStatus::UserSeeded,
        source_language: "English".to_string(),
        target_language: "Italian".to_string(),
        source_count: 0,
    };

    let json = glossary_fingerprint(GlossaryFormat::Json, 800, None, std::slice::from_ref(&term));
    let prose = glossary_fingerprint(GlossaryFormat::Prose, 800, None, &[term]);

    assert_ne!(json, prose);
}

#[test]
fn applied_double_check_corrections_update_matching_blocks() {
    let mut translations = vec![SegmentTranslation {
        segment_id: SegmentId("seg_a".to_string()),
        ordinal: 0,
        block_ids: vec![BlockId("b_000000".to_string())],
        blocks: vec![BlockTranslation {
            block_id: BlockId("b_000000".to_string()),
            text: "vecchio testo".to_string(),
        }],
        checksum: "checksum".to_string(),
        status: SegmentStatus::Succeeded,
        template: "translate_segment".to_string(),
        error: None,
        input_tokens: Some(10),
        input_cached_tokens: Some(0),
        output_tokens: Some(12),
        tokens_estimated: false,
        findings: Vec::new(),
    }];
    let corrections = vec![
        bookforge_llm::CorrectionRecord {
            item_id: "seg_a:b_000000".to_string(),
            segment_id: SegmentId("seg_a".to_string()),
            block_id: BlockId("b_000000".to_string()),
            original_translation: "vecchio testo".to_string(),
            corrected_translation: Some("testo corretto".to_string()),
            status: bookforge_llm::CorrectionStatus::Applied,
            issues: Vec::new(),
        },
        bookforge_llm::CorrectionRecord {
            item_id: "seg_a:b_000000".to_string(),
            segment_id: SegmentId("seg_a".to_string()),
            block_id: BlockId("b_000000".to_string()),
            original_translation: "testo corretto".to_string(),
            corrected_translation: Some("non applicato".to_string()),
            status: bookforge_llm::CorrectionStatus::Unresolved,
            issues: Vec::new(),
        },
    ];

    let changed = apply_double_check_corrections(&mut translations, &corrections);

    assert_eq!(changed, vec!["seg_a".to_string()]);
    assert_eq!(translations[0].blocks[0].text, "testo corretto");
}

#[test]
fn suspicious_qa_ignores_matching_inline_markers() {
    let segment = marked_segment("seg_marker", 0, "<m1>Hello</m1>");
    let translation = translation_for(
        &segment,
        "<m1>Ciao</m1>",
        "stored",
        SegmentStatus::Succeeded,
    );

    let candidates = suspicious_qa_candidates(&[segment], &[translation]);

    assert!(
        candidates.is_empty(),
        "matching inline markers alone should not make a segment suspicious"
    );
}

#[test]
fn suspicious_qa_includes_marker_id_mismatch() {
    let segment = marked_segment("seg_marker", 0, "<m1>Hello</m1>");
    let translation = translation_for(
        &segment,
        "<m2>Ciao</m2>",
        "stored",
        SegmentStatus::Succeeded,
    );

    let candidates = suspicious_qa_candidates(&[segment], &[translation]);

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].segment_id.0, "seg_marker");
}

#[test]
fn suspicious_qa_includes_marker_shape_mismatch() {
    let segment = marked_segment("seg_marker", 0, "<m1>Hello</m1>");
    let translation = translation_for(&segment, "<m1/>", "stored", SegmentStatus::Succeeded);

    let candidates = suspicious_qa_candidates(&[segment], &[translation]);

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].segment_id.0, "seg_marker");
}

#[test]
fn suspicious_qa_includes_malformed_marker() {
    let segment = marked_segment("seg_marker", 0, "<m1>Hello</m1>");
    let translation = translation_for(&segment, "<m1>Ciao", "stored", SegmentStatus::Succeeded);

    let candidates = suspicious_qa_candidates(&[segment], &[translation]);

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].segment_id.0, "seg_marker");
}

fn marked_segment(id: &str, ordinal: usize, text: &str) -> Segment {
    let mut segment = segment(id, ordinal);
    segment.source.text = text.to_string();
    segment.source.blocks[0].text = text.to_string();
    segment.constraints.preserve_markers = bookforge_core::marker::marker_ids_in_text(text);
    segment
}

fn translation_for(
    segment: &Segment,
    text: &str,
    template: &str,
    status: SegmentStatus,
) -> SegmentTranslation {
    SegmentTranslation {
        segment_id: segment.id.clone(),
        ordinal: segment.ordinal,
        block_ids: segment.block_ids.clone(),
        blocks: vec![BlockTranslation {
            block_id: segment.source.blocks[0].block_id.clone(),
            text: text.to_string(),
        }],
        checksum: segment.checksum.clone(),
        status,
        template: template.to_string(),
        error: None,
        input_tokens: Some(1),
        input_cached_tokens: Some(0),
        output_tokens: Some(1),
        tokens_estimated: false,
        findings: Vec::new(),
    }
}

fn segment(id: &str, ordinal: usize) -> Segment {
    let block_id = BlockId(format!("b_{ordinal:06}"));
    Segment {
        id: SegmentId(id.to_string()),
        section_id: SectionId("sec_000000".to_string()),
        ordinal,
        block_ids: vec![block_id.clone()],
        source: SegmentSource {
            text: format!("Source {ordinal}"),
            blocks: vec![SegmentBlock {
                block_id,
                kind: "paragraph".to_string(),
                text: format!("Source {ordinal}"),
                text_runs: vec![SegmentTextRun {
                    id: format!("r{ordinal}"),
                    text: format!("Source {ordinal}"),
                }],
                protected_spans: Vec::new(),
            }],
            token_estimate: 2,
        },
        context: SegmentContext::default(),
        metadata: SegmentMetadata::default(),
        constraints: SegmentConstraints::default(),
        checksum: format!("checksum_{ordinal}"),
    }
}

fn temp_path(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    // Counter disambiguates calls that share a timestamp (the clock is coarse
    // on some platforms), keeping parallel tests off each other's temp files.
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "bookforge-cli-test-{}-{nanos}-{seq}-{name}",
        std::process::id()
    ))
}

fn build_translation_fixture(path: &std::path::Path) {
    build_epub_fixture(path, "en", &["Hello world.".to_string()]);
}

/// Writes a minimal single-chapter EPUB whose body is `paragraphs`.
///
/// The preflight tests need real books rather than in-memory `Book` values,
/// because the point is to exercise parse -> segmentation -> plan. They must not
/// reach into `tests/`: that directory is gitignored (it holds the owner's real
/// books), so anything reading from it passes locally and fails in CI.
fn build_epub_fixture(path: &std::path::Path, language: &str, paragraphs: &[String]) {
    let body = paragraphs
        .iter()
        .map(|paragraph| format!("<p>{paragraph}</p>"))
        .collect::<String>();
    let file = fs::File::create(path).expect("fixture EPUB should be creatable");
    let mut zip = zip::ZipWriter::new(file);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    zip.start_file("mimetype", stored).unwrap();
    zip.write_all(b"application/epub+zip").unwrap();
    zip.start_file("META-INF/container.xml", deflated).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
    )
    .unwrap();
    zip.start_file("content.opf", deflated).unwrap();
    zip.write_all(
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">orchestration-fixture</dc:identifier>
    <dc:title></dc:title>
    <dc:language>{language}</dc:language>
  </metadata>
  <manifest>
    <item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="chapter"/></spine>
</package>"#
        )
        .as_bytes(),
    )
    .unwrap();
    zip.start_file("chapter.xhtml", deflated).unwrap();
    zip.write_all(
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>Chapter</title></head>
<body>{body}</body>
</html>"#
        )
        .as_bytes(),
    )
    .unwrap();
    zip.finish().unwrap();
}

async fn spawn_openai_prefix_server() -> (String, tokio::task::JoinHandle<()>) {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("test server should bind");
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            let header_end = loop {
                let Ok(read) = stream.read(&mut chunk).await else {
                    break None;
                };
                if read == 0 {
                    break None;
                }
                request.extend_from_slice(&chunk[..read]);
                if let Some(index) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    break Some(index + 4);
                }
            };
            let Some(header_end) = header_end else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .or_else(|| line.strip_prefix("content-length: "))
                })
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            while request.len() < header_end + content_length {
                let Ok(read) = stream.read(&mut chunk).await else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }

            let body: serde_json::Value =
                serde_json::from_slice(&request[header_end..header_end + content_length]).unwrap();
            let user = body["messages"][1]["content"].as_str().unwrap();
            let user = user.replace("\r\n", "\n");
            let segment_id = user
                .rsplit_once(r#""segment_id": ""#)
                .and_then(|(_, value)| value.split('"').next())
                .unwrap();
            let completion =
                if let Some((_, source_blocks)) = user.split_once("Source blocks:\n\n```json\n") {
                    let source_blocks = source_blocks.split_once("\n```").unwrap().0;
                    let blocks = serde_json::from_str::<Vec<serde_json::Value>>(source_blocks)
                        .unwrap()
                        .into_iter()
                        .map(|block| {
                            serde_json::json!({
                                "block_id": block["block_id"],
                                "translation": format!(
                                    "[English] {}",
                                    block["text"].as_str().unwrap()
                                ),
                            })
                        })
                        .collect::<Vec<_>>();
                    serde_json::json!({"segment_id": segment_id, "blocks": blocks}).to_string()
                } else {
                    let source = user
                        .split_once("Source segment:\n\n```txt\n")
                        .and_then(|(_, value)| value.split_once("\n```"))
                        .map(|(source, _)| source)
                        .unwrap();
                    serde_json::json!({
                        "segment_id": segment_id,
                        "translation": format!("[English] {source}"),
                    })
                    .to_string()
                };
            let response_body = serde_json::json!({
                "choices": [{
                    "message": {"content": completion},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1}
            })
            .to_string();
            let response_headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            stream.write_all(response_headers.as_bytes()).await.unwrap();
            stream.write_all(response_body.as_bytes()).await.unwrap();
            let _ = stream.shutdown().await;
        }
    });

    (format!("http://{address}"), server)
}

#[derive(Clone, Copy)]
enum Wave7FixtureRole {
    Draft,
    Bible,
    Review,
}

async fn spawn_wave7_fixture(
    role: Wave7FixtureRole,
) -> (
    String,
    Arc<Mutex<Vec<(String, String)>>>,
    tokio::task::JoinHandle<()>,
) {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("wave-7 fixture should bind");
    let address = listener.local_addr().unwrap();
    let recorded: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let records = recorded.clone();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            let header_end = loop {
                let Ok(read) = stream.read(&mut chunk).await else {
                    break None;
                };
                if read == 0 {
                    break None;
                }
                request.extend_from_slice(&chunk[..read]);
                if let Some(index) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    break Some(index + 4);
                }
            };
            let Some(header_end) = header_end else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .or_else(|| line.strip_prefix("content-length: "))
                })
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            while request.len() < header_end + content_length {
                let Ok(read) = stream.read(&mut chunk).await else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }

            let body: serde_json::Value =
                serde_json::from_slice(&request[header_end..header_end + content_length]).unwrap();
            let model = body["model"].as_str().unwrap_or_default().to_string();
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let system = messages
                .iter()
                .find(|message| message["role"] == "system")
                .and_then(|message| message["content"].as_str())
                .unwrap_or_default()
                .to_string();
            let user = messages
                .iter()
                .rev()
                .find(|message| message["role"] == "user")
                .and_then(|message| message["content"].as_str())
                .unwrap_or_default()
                .replace("\r\n", "\n");
            records
                .lock()
                .unwrap()
                .push((model.clone(), format!("{system}\n{user}")));

            let content = match role {
                Wave7FixtureRole::Draft => {
                    if system.contains("compare an English passage") {
                        "yes".to_string()
                    } else if let Some((_, source_blocks)) =
                        user.split_once("Source blocks:\n\n```json\n")
                    {
                        let segment_id = user
                            .rsplit_once(r#""segment_id": ""#)
                            .and_then(|(_, value)| value.split('"').next())
                            .unwrap_or_default();
                        let source_blocks = source_blocks.split_once("\n```").unwrap().0;
                        let blocks = serde_json::from_str::<Vec<serde_json::Value>>(source_blocks)
                            .unwrap()
                            .into_iter()
                            .map(|block| {
                                let source = block["text"].as_str().unwrap_or_default();
                                let translation = if source.contains("Vashti") {
                                    "Вашти сказал да."
                                } else if source.contains("bureaucratic") {
                                    "В настоящее время осуществляется принятие решения в целях повышения качества работы всех сотрудников отдела, которые каждый день собирают данные, проверяют отчёты, обсуждают планы, готовят документы, проводят встречи, обсуждают риски и следят за сроками выполнения задач, чтобы итоговый результат соответствовал ожиданиям руководства, потребностям пользователей, требованиям заказчика, стандартам качества, внутренним правилам компании и установленным нормам безопасности на всех этапах производства и сопровождения."
                                } else {
                                    "Глава."
                                };
                                serde_json::json!({
                                    "block_id": block["block_id"],
                                    "translation": translation,
                                })
                            })
                            .collect::<Vec<_>>();
                        serde_json::json!({"segment_id": segment_id, "blocks": blocks}).to_string()
                    } else if let Some((_, value)) = user.rsplit_once(r#""segment_id": ""#) {
                        let segment_id = value.split('"').next().unwrap_or_default();
                        serde_json::json!({
                            "segment_id": segment_id,
                            "translation": "Вашти сказал да.",
                        })
                        .to_string()
                    } else {
                        "yes".to_string()
                    }
                }
                Wave7FixtureRole::Bible => serde_json::json!({
                    "summary": "test book",
                    "entities": [{
                        "source_name": "Vashti",
                        "target_name": "Вашти",
                        "gender_target": "f",
                        "role": "hero"
                    }],
                    "glossary_terms": [],
                    "style": {}
                })
                .to_string(),
                Wave7FixtureRole::Review => {
                    if system.contains("Return strict JSON patches only") {
                        let (bad_ru, fixed_ru) = if user.contains("В настоящее время") {
                            ("В настоящее время", "Сейчас")
                        } else {
                            ("сказал", "сказала")
                        };
                        let block_id = user
                            .split_once("block_id=\"")
                            .and_then(|(_, rest)| rest.split('"').next())
                            .unwrap_or_default();
                        serde_json::json!({"patches": [{
                            "block_id": block_id,
                            "bad_ru": bad_ru,
                            "fixed_ru": fixed_ru,
                            "reason": "female gender agreement",
                            "src_quote": "Vashti said",
                            "category": "grammar",
                            "severity": "HIGH"
                        }]})
                        .to_string()
                    } else if system.contains("Return strict JSON verdict only") {
                        serde_json::json!({
                            "approved": true,
                            "confidence": 0.95,
                            "reason": "fixes gender"
                        })
                        .to_string()
                    } else {
                        "{}".to_string()
                    }
                }
            };
            let response_body = serde_json::json!({
                "choices": [{
                    "message": {"content": content},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1}
            })
            .to_string();
            let response_headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            stream.write_all(response_headers.as_bytes()).await.unwrap();
            stream.write_all(response_body.as_bytes()).await.unwrap();
            let _ = stream.shutdown().await;
        }
    });
    (format!("http://{address}"), recorded, server)
}

fn progress_event_kinds(events: &[bookforge_core::ProgressEvent]) -> Vec<String> {
    events
        .iter()
        .map(|event| {
            serde_json::to_value(event)
                .unwrap()
                .as_object()
                .and_then(|object| object.keys().next())
                .expect("progress event should serialize as a tagged object")
                .clone()
        })
        .collect()
}

#[test]
fn provider_config_sets_provider_max_attempts() {
    use bookforge_core::RetryAfterPolicy;
    let cfg = provider_config(
        "openrouter",
        None,
        None,
        None,
        120,
        2,
        bookforge_core::ReasoningMode::Auto,
        RetryAfterPolicy::JitteredExponential,
        30,
        32,
        bookforge_core::JsonMode::Auto,
    )
    .expect("provider_config should build");
    assert_eq!(cfg.provider_max_attempts, 2);

    let cfg = provider_config(
        "openrouter",
        None,
        None,
        None,
        120,
        0,
        bookforge_core::ReasoningMode::Auto,
        RetryAfterPolicy::JitteredExponential,
        30,
        32,
        bookforge_core::JsonMode::Auto,
    )
    .expect("provider_config should build");
    assert_eq!(cfg.provider_max_attempts, 1);
}

#[test]
fn provider_config_uses_resolved_json_mode() {
    let cfg = provider_config(
        "openrouter",
        None,
        None,
        None,
        120,
        1,
        bookforge_core::ReasoningMode::Off,
        bookforge_core::RetryAfterPolicy::JitteredExponential,
        15,
        64,
        bookforge_core::JsonMode::PromptOnly,
    )
    .expect("provider_config should build");

    assert_eq!(cfg.json_mode, bookforge_core::JsonMode::PromptOnly);
}

#[test]
fn provider_config_accepts_openai_compatible_with_model_and_base_url() {
    let cfg = provider_config(
        "openai-compatible",
        Some("provider/model"),
        Some("https://api.example.com/v1"),
        Some("OPENAI_API_KEY"),
        120,
        1,
        bookforge_core::ReasoningMode::Auto,
        bookforge_core::RetryAfterPolicy::JitteredExponential,
        15,
        64,
        bookforge_core::JsonMode::Auto,
    )
    .expect("openai-compatible should build with model and base URL");

    assert_eq!(cfg.base_url, "https://api.example.com/v1");
    assert_eq!(cfg.model, "provider/model");
    assert_eq!(cfg.api_key_env, "OPENAI_API_KEY");
}

#[test]
fn provider_config_requires_openai_compatible_base_url_and_model() {
    let missing_base_url = provider_config(
        "openai-compatible",
        Some("provider/model"),
        None,
        None,
        120,
        1,
        bookforge_core::ReasoningMode::Auto,
        bookforge_core::RetryAfterPolicy::JitteredExponential,
        15,
        64,
        bookforge_core::JsonMode::Auto,
    )
    .expect_err("missing base URL should fail");
    assert!(
        missing_base_url
            .to_string()
            .contains("--base-url is required")
    );

    let missing_model = provider_config(
        "openai-compatible",
        None,
        Some("https://api.example.com/v1"),
        None,
        120,
        1,
        bookforge_core::ReasoningMode::Auto,
        bookforge_core::RetryAfterPolicy::JitteredExponential,
        15,
        64,
        bookforge_core::JsonMode::Auto,
    )
    .expect_err("missing model should fail");
    assert!(missing_model.to_string().contains("--model is required"));
}

#[test]
fn retry_amplification_warning_emitted_for_high_attempt_product() {
    let mut settings = TranslationProfile::Safe.resolve();
    settings.scheduler.max_attempts = 3;
    settings.provider.provider_max_attempts = 2;
    settings.provider.validation_max_attempts = 1;

    let warning = retry_amplification_warning(&settings).expect("warning expected");
    assert!(warning.contains("scheduler attempts 3 x provider attempts 2"));
    assert!(warning.contains("up to 6 calls"));
}

fn translate_args_with_preset(
    provider_preset: Option<bookforge_core::ProviderPreset>,
) -> TranslateArgs {
    TranslateArgs {
        input: temp_path("input.epub"),
        plan: false,
        language: LanguageArgs {
            source: Some("English".to_string()),
            target: "Italian".to_string(),
        },
        provider: CliProviderArgs {
            provider: "deepseek".to_string(),
            model: None,
            base_url: None,
            api_key_env: None,
            timeout_seconds: None,
        },
        profile: TranslationProfile::V1Fast,
        max_segment_tokens: None,
        context_tokens: None,
        batch_target_tokens: None,
        batch_max_items: None,
        compact_prompts: None,
        retry_failed_only: None,
        adaptive_concurrency: None,
        turbo_text_only: false,
        concurrency: None,
        max_attempts: None,
        provider_max_attempts: None,
        validation_max_attempts: None,
        out: None,
        creator: None,
        mode: bookforge_core::BilingualMode::Replace,
        bilingual_css: None,
        bilingual_style: bookforge_core::BilingualStyle::Minimal,
        bilingual_separator: " / ".to_string(),
        validate_output: false,
        strict_epubcheck: false,
        book_id: None,
        auto_bible: false,
        bible_provider: None,
        bible_model: None,
        bible_base_url: None,
        bible_api_key_env: None,
        genre: None,
        series_id: None,
        glossary: Vec::new(),
        glossary_budget_tokens: 800,
        glossary_format: GlossaryFormat::Json,
        prompt_extra: None,
        context_window: 0,
        context_budget_tokens: 1200,
        context_scope: bookforge_core::config::ContextScope::Chapter,
        context_strict: false,
        style: Vec::new(),
        author_style: Default::default(),
        entities: Vec::new(),
        qa: QaMode::Off,
        qa_concurrency: 8,
        qa_batch_target_tokens: None,
        qa_max_output_tokens: None,
        qa_reasoning: None,
        qa_model: None,
        qa_provider: None,
        qa_base_url: None,
        qa_api_key_env: None,
        double_check: DoubleCheckMode::Off,
        double_check_model: None,
        double_check_provider: None,
        double_check_base_url: None,
        double_check_api_key_env: None,
        double_check_reasoning: None,
        no_double_check_consistency: false,
        double_check_concurrency: 4,
        double_check_batch_target_tokens: None,
        auto_correct: false,
        correction_rounds: 1,
        fallback_provider: None,
        fallback_model: None,
        fallback_base_url: None,
        fallback_api_key_env: None,
        fallback_only: FallbackScope::Failed,
        reasoning: None,
        no_thinking: false,
        model_context_tokens: None,
        max_output_tokens: None,
        batch_max_output_tokens: None,
        max_job_requests: None,
        max_job_tokens: None,
        max_job_cost_usd: None,
        no_cache: false,
        model_revision: None,
        json_mode: bookforge_core::JsonMode::Auto,
        ui: crate::progress::UiMode::Quiet,
        progress_jsonl: None,
        provider_preset,
        gemini_key_pool: false,
        gemini_proxy: None,
        ru_full: false,
        decision_judge: true,
    }
}

/// A book-shaped EPUB in one of two scripts, for the preflight tests.
///
/// Both scripts get the same paragraph count and the same character count per
/// paragraph, so the only thing that differs between them is the script itself.
/// That is the variable the plan routes on, and holding the rest equal is what
/// makes a difference in the resulting settings attributable to it.
///
/// The returned `TempDir` owns the file and must stay alive while it is read.
fn scripted_book_fixture(caseless: bool) -> (tempfile::TempDir, PathBuf) {
    // Long enough that the plan sees a distribution rather than a single point,
    // and that the per-paragraph token estimate lands in the range where the
    // batch bounds actually move.
    const PARAGRAPHS: usize = 60;
    const CHARACTERS_PER_PARAGRAPH: usize = 600;

    let (language, sentence) = if caseless {
        ("zh", "矛盾的普遍性和特殊性的关系是矛盾问题的精髓。")
    } else {
        ("en", "The universal and the particular in contradiction. ")
    };
    let paragraphs = (0..PARAGRAPHS)
        .map(|_| {
            sentence
                .chars()
                .cycle()
                .take(CHARACTERS_PER_PARAGRAPH)
                .collect::<String>()
        })
        .collect::<Vec<_>>();

    let temp = tempfile::tempdir().expect("temp dir should be created");
    let path = temp.path().join(if caseless {
        "caseless.epub"
    } else {
        "cased.epub"
    });
    build_epub_fixture(&path, language, &paragraphs);
    (temp, path)
}

#[test]
fn explicit_batch_flag_beats_plan_while_unset_fields_are_filled() {
    let (_fixture, input) = scripted_book_fixture(true);
    let mut args = translate_args_with_preset(None);
    args.input = input;
    args.plan = true;
    args.provider.provider = "mock".to_string();
    args.provider.model = Some("mock-prefix-target".to_string());
    args.batch_max_items = Some(64);

    let effective_provider = apply_provider_preset(&args.provider, args.provider_preset);
    let (settings, application) =
        orchestration::resolve_settings_and_plan(&args, &effective_provider)
            .expect("planned settings should resolve");
    let applied = application.expect("--plan should produce an application");

    assert_eq!(settings.batch.max_items, 64, "explicit flag must win");
    assert!(
        settings.batch.target_tokens < TranslationProfile::V1Fast.resolve().batch.target_tokens,
        "the unset CJK token target should be filled by the plan"
    );
    assert!(
        applied
            .applied_plan
            .decisions
            .iter()
            .any(|decision| decision.setting == "batch_target_tokens")
    );
    assert!(
        applied
            .applied_plan
            .decisions
            .iter()
            .all(|decision| decision.setting != "batch_max_items"),
        "an explicit field must not be attributed to the plan"
    );
}

#[test]
fn translate_without_plan_preserves_resolved_settings_bytes() {
    let args = translate_args_with_preset(None);
    let expected =
        bookforge_core::ResolvedRunSettingsSnapshot::from_settings(&resolve_settings(&args));
    let effective_provider = apply_provider_preset(&args.provider, args.provider_preset);
    let (actual, application) =
        orchestration::resolve_settings_and_plan(&args, &effective_provider)
            .expect("ordinary settings should resolve");
    let actual = bookforge_core::ResolvedRunSettingsSnapshot::from_settings(&actual);

    assert!(application.is_none());
    assert_eq!(
        serde_json::to_vec(&actual).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    assert_eq!(
        serde_json::to_vec(&bookforge_core::FinalizeCheckpointSnapshot::default()).unwrap(),
        br#"{"double_check_complete":false}"#,
        "an absent plan must not change legacy snapshot bytes"
    );
}

#[test]
fn caseless_and_cased_translate_preflights_apply_different_settings() {
    let planned_settings = |input: &std::path::Path| {
        let mut args = translate_args_with_preset(None);
        args.input = input.to_path_buf();
        args.plan = true;
        args.provider.provider = "mock".to_string();
        args.provider.model = Some("mock-prefix-target".to_string());
        let effective_provider = apply_provider_preset(&args.provider, args.provider_preset);
        let (settings, application) =
            orchestration::resolve_settings_and_plan(&args, &effective_provider)
                .expect("EPUB preflight should succeed");
        assert!(application.is_some());
        settings
    };

    // `plan.rs` pins the rule itself against in-memory books. This asserts the
    // same divergence survives the real path: EPUB parse, segmentation, then
    // settings resolution.
    let (_caseless_fixture, caseless_input) = scripted_book_fixture(true);
    let (_cased_fixture, cased_input) = scripted_book_fixture(false);
    let caseless = planned_settings(&caseless_input);
    let cased = planned_settings(&cased_input);

    assert!(caseless.batch.target_tokens < cased.batch.target_tokens);
    assert!(caseless.batch.max_items < cased.batch.max_items);
}

#[tokio::test]
async fn applied_plan_decisions_and_reasons_are_persisted_in_run_snapshot() {
    let temp = tempfile::tempdir().expect("temp dir should be created");
    let input = temp.path().join("input.epub");
    let output = temp.path().join("output.epub");
    let store_path = temp.path().join("jobs.sqlite");
    build_translation_fixture(&input);

    let mut args = translate_args_with_preset(None);
    args.input = input.clone();
    args.out = Some(output.clone());
    args.plan = true;
    args.provider.provider = "mock".to_string();
    args.provider.model = Some("mock-prefix-target".to_string());
    let effective_provider = apply_provider_preset(&args.provider, args.provider_preset);
    let (settings, application) =
        orchestration::resolve_settings_and_plan(&args, &effective_provider)
            .expect("planned settings should resolve");
    let config = TranslationConfig {
        source_language: args.language.source.clone(),
        target_language: args.language.target.clone(),
        provider: "mock".to_string(),
        model: Some("mock-prefix-target".to_string()),
        concurrency: settings.scheduler.concurrency,
        max_attempts: settings.scheduler.max_attempts,
        output,
    };
    let progress = Arc::new(RecordingProgressSink::default());
    orchestration::run_mock_translation_with_store(
        &input,
        &config,
        &effective_provider,
        &args,
        &settings,
        application,
        &tokio_util::sync::CancellationToken::new(),
        progress.clone(),
        Some(JobStore::open(&store_path).unwrap()),
    )
    .await
    .expect("mock translation should finish");

    let job_id = progress
        .events
        .lock()
        .unwrap()
        .iter()
        .find_map(|event| match event {
            bookforge_core::ProgressEvent::JobCreated { job_id, .. } => Some(job_id.clone()),
            _ => None,
        })
        .expect("job creation should be reported");
    let snapshot = JobStore::open(&store_path)
        .unwrap()
        .load_job_config_snapshot(&job_id)
        .unwrap()
        .expect("run snapshot should exist");
    let applied = snapshot
        .finalize
        .applied_plan
        .expect("run snapshot should record the applied plan");

    assert_eq!(
        applied.schema_version,
        crate::commands::plan::PLAN_SCHEMA_VERSION
    );
    assert!(!applied.decisions.is_empty());
    assert!(
        applied
            .decisions
            .iter()
            .all(|decision| !decision.reason.trim().is_empty())
    );
}

#[test]
fn explicit_cli_concurrency_overrides_provider_preset() {
    let mut args =
        translate_args_with_preset(Some(bookforge_core::ProviderPreset::OpenRouterPaidFast));
    args.concurrency = Some(8);
    let settings = resolve_settings(&args);
    assert_eq!(settings.scheduler.concurrency, 8);
}

#[test]
fn explicit_cli_provider_max_attempts_overrides_provider_preset() {
    let mut args =
        translate_args_with_preset(Some(bookforge_core::ProviderPreset::OpenRouterPaidFast));
    args.provider_max_attempts = Some(3);
    let settings = resolve_settings(&args);
    assert_eq!(settings.provider.provider_max_attempts, 3);
}

#[test]
fn provider_preset_runtime_is_reflected_in_resolved_settings() {
    let args = translate_args_with_preset(Some(bookforge_core::ProviderPreset::OpenRouterFree));
    let settings = resolve_settings(&args);
    assert_eq!(settings.scheduler.concurrency, 2);
    assert_eq!(
        settings.provider.retry_after_policy,
        bookforge_core::RetryAfterPolicy::RespectHeader
    );
    assert_eq!(settings.provider.max_idle_per_host, 8);
}

#[test]
fn toki_pona_style_applies_expansion_aware_sizing_before_first_request() {
    let mut args = translate_args_with_preset(None);
    args.language.target = "Toki Pona".to_string();

    let settings = resolve_settings(&args);
    assert_eq!(settings.segmentation.max_segment_tokens, 200);
    assert_eq!(settings.batch.target_tokens, 200);
    assert_eq!(settings.batch.max_items, 1);
    assert!(!settings.batch.adaptive_sizing);
}

#[test]
fn explicit_toki_pona_sizing_overrides_built_in_style_policy() {
    let mut args = translate_args_with_preset(None);
    args.language.target = "Toki Pona".to_string();
    args.max_segment_tokens = Some(2_000);
    args.batch_target_tokens = Some(2_500);
    args.batch_max_items = Some(24);

    let settings = resolve_settings(&args);
    assert_eq!(settings.segmentation.max_segment_tokens, 2_000);
    assert_eq!(settings.batch.target_tokens, 2_500);
    assert_eq!(settings.batch.max_items, 24);
}

#[test]
fn explicit_reasoning_flag_overrides_v1_fast_preset_and_plan() {
    use bookforge_core::ReasoningMode;

    // v1-fast and provider presets default to Off.
    let preset_args =
        translate_args_with_preset(Some(bookforge_core::ProviderPreset::DeepSeekPaid));
    assert_eq!(
        resolve_settings(&preset_args).provider.reasoning_mode,
        ReasoningMode::Off
    );

    // Explicit --reasoning on overrides both v1-fast and provider presets.
    let mut on_args =
        translate_args_with_preset(Some(bookforge_core::ProviderPreset::DeepSeekPaid));
    on_args.reasoning = Some(ReasoningMode::On);
    assert_eq!(
        resolve_settings(&on_args).provider.reasoning_mode,
        ReasoningMode::On
    );

    // Explicit --reasoning auto overrides v1-fast back to Auto and survives --plan.
    let (_dir, epub_path) = scripted_book_fixture(false);
    let mut auto_args = translate_args_with_preset(None);
    auto_args.input = epub_path;
    auto_args.profile = bookforge_core::TranslationProfile::Balanced;
    auto_args.provider.provider = "deepseek".to_string();
    auto_args.provider.model = Some("deepseek-v4.1-flash".to_string());
    auto_args.reasoning = Some(ReasoningMode::On);
    let mut settings = resolve_settings(&auto_args);
    let book = bookforge_epub::read_epub(&auto_args.input).expect("read fixture epub");
    let plan = crate::commands::plan::plan_book(
        &book,
        &auto_args.input,
        auto_args.language.source.as_deref(),
        &auto_args.language.target,
        &auto_args.provider.provider,
        auto_args.provider.model.as_deref(),
    )
    .expect("plan should compute");
    assert!(plan.provider.reasoning_model);
    assert!(plan.recommendations.no_thinking.value);
    let applied = apply_plan_recommendations(&auto_args, &mut settings, &plan);
    assert_eq!(settings.provider.reasoning_mode, ReasoningMode::On);
    assert!(
        applied
            .decisions
            .iter()
            .all(|d| d.setting != "thinking_disabled"),
        "plan must not overwrite explicit --reasoning"
    );

    // Legacy --no-thinking continues to disable reasoning.
    let mut legacy_args = translate_args_with_preset(None);
    legacy_args.profile = bookforge_core::TranslationProfile::Balanced;
    legacy_args.no_thinking = true;
    assert_eq!(
        resolve_settings(&legacy_args).provider.reasoning_mode,
        ReasoningMode::Off
    );
}

#[tokio::test]
async fn ru_full_mock_pipeline_runs_single_editorial_stage_before_epub() {
    let temp = tempfile::tempdir().expect("temp dir");
    let input = temp.path().join("ru-full.epub");
    build_translation_fixture(&input);
    let output = temp.path().join("ru-full.out.epub");
    let store_path = temp.path().join("ru-full.sqlite");
    let mut settings = TranslationProfile::V1Fast.resolve();
    settings.batch.enabled = false;
    settings.scheduler.concurrency = 1;
    settings.scheduler.max_attempts = 1;
    settings.provider.provider_max_attempts = 1;
    settings.provider.json_mode = bookforge_core::JsonMode::PromptOnly;
    let mut args = translate_args_with_preset(None);
    args.input = input.clone();
    args.out = Some(output.clone());
    args.language.target = "Russian".to_string();
    args.provider.provider = "mock".to_string();
    args.provider.model = Some("mock-prefix-target".to_string());
    args.ru_full = true;
    args.ui = crate::progress::UiMode::Quiet;
    let config = TranslationConfig {
        source_language: Some("English".to_string()),
        target_language: "Russian".to_string(),
        provider: "mock".to_string(),
        model: Some("mock-prefix-target".to_string()),
        concurrency: 1,
        max_attempts: 1,
        output: output.clone(),
    };
    let progress = Arc::new(RecordingProgressSink::default());
    orchestration::run_mock_translation_with_store(
        &input,
        &config,
        &args.provider,
        &args,
        &settings,
        None,
        &tokio_util::sync::CancellationToken::new(),
        progress.clone(),
        Some(JobStore::open(&store_path).unwrap()),
    )
    .await
    .expect("ru-full mock pipeline should finish");

    assert!(
        output.is_file(),
        "final EPUB must be published after the review stage"
    );
    let store = JobStore::open(&store_path).unwrap();
    let job_id = progress
        .events
        .lock()
        .unwrap()
        .iter()
        .find_map(|event| match event {
            bookforge_core::ProgressEvent::JobCreated { job_id, .. } => Some(job_id.clone()),
            _ => None,
        })
        .expect("job id recorded");
    let findings = store.segment_qa_findings(&job_id).unwrap();
    assert!(
        findings
            .iter()
            .any(|finding| finding.kind.starts_with("editorial_ruqa_")),
        "review stage must persist editorial_ruqa findings: {findings:?}"
    );
    assert!(
        findings
            .iter()
            .all(|finding| !finding.kind.starts_with("editorial_dc_")),
        "ru-full preset must not run double_check/correct_batch by default: {findings:?}"
    );
    let passport_path = output.with_extension("passport.json");
    let passport: serde_json::Value =
        serde_json::from_slice(&fs::read(&passport_path).expect("passport written after EPUB"))
            .expect("passport JSON");
    let criteria: Vec<&str> = passport["criteria"]
        .as_array()
        .expect("criteria array")
        .iter()
        .filter_map(|criterion| criterion["id"].as_str())
        .collect();
    assert_eq!(criteria.first().copied(), Some("AC-01"));
    assert_eq!(criteria.last().copied(), Some("AC-09"));
    assert_eq!(criteria.len(), 9);
}

#[test]
fn f64_ru_full_json_ui_emits_no_human_stdout_lines() {
    let report = crate::commands::ru_qa::ReviewJobReport {
        blocks_audited: 2,
        findings_saved: 1,
        patches_applied: 1,
        decision_status: "skipped (no Gemini key)".into(),
        semantic_status: "ran".into(),
        patch_status: "ran".into(),
        rusyntax_on: false,
        stages: Default::default(),
    };
    let json_lines = super::finalization::ru_full_review_stdout_lines(
        crate::progress::UiMode::Json,
        "job_1",
        &report,
        report.rusyntax_on,
    );
    assert!(
        json_lines.is_empty(),
        "--ui json must not emit raw println lines: {json_lines:?}"
    );
    // Every line the JSON UI owns is serialized by the JSONL machinery.
    for kind in ["stage_started", "warning"] {
        let envelope = serde_json::json!({"event": kind, "message": "review-job completed"});
        let line = serde_json::to_string(&envelope).unwrap();
        serde_json::from_str::<serde_json::Value>(&line)
            .expect("stdout JSONL line must parse as JSON");
    }
    let human_lines = super::finalization::ru_full_review_stdout_lines(
        crate::progress::UiMode::Auto,
        "job_1",
        &report,
        report.rusyntax_on,
    );
    assert_eq!(human_lines.len(), 1);
    assert!(human_lines[0].contains("skipped (no Gemini key)"));
    assert!(
        human_lines[0].contains("rusyntax=OFF"),
        "missing ru-syntax must report OFF, not the old hardcoded ON: {}",
        human_lines[0]
    );
}

#[test]
fn h7_06_double_check_findings_use_editorial_dc_namespace() {
    let temp = tempfile::tempdir().expect("temp dir");
    let input = temp.path().join("input.epub");
    build_translation_fixture(&input);
    let store = JobStore::open(temp.path().join("jobs.sqlite")).expect("store opens");
    let job = store
        .create_job(CreateJob {
            input: &input,
            output: &temp.path().join("output.epub"),
            source_lang: Some("English"),
            target_lang: "Russian",
            provider: "mock",
            model: "mock",
            base_url: None,
            api_key_env: None,
            book_id: None,
            series_id: None,
        })
        .expect("job created");
    let book = bookforge_epub::read_epub(&input).expect("fixture read");
    let segments = bookforge_core::segment::build_segments(
        &book,
        &TranslationProfile::Safe.resolve().segmentation,
    )
    .expect("segments");
    store
        .insert_segments(&job.id, &segments, "v3", "mock", "mock", "test")
        .expect("segments inserted");
    let input = bookforge_store::EditorialQaFindingInput {
        segment_id: &segments[0].id.0,
        block_id: segments[0].block_ids.first().map(|id| id.0.as_str()),
        kind: "mistranslation",
        severity: "high",
        message: "double-check finding",
        source_excerpt: None,
        translation_excerpt: None,
        suggested_translation: None,
        reviewer_model: Some("double-check"),
    };
    super::finalization::persist_double_check_findings(&store, &job.id, &[input])
        .expect("dc findings persist");
    let kinds: Vec<String> = store
        .segment_qa_findings(&job.id)
        .expect("findings")
        .into_iter()
        .map(|finding| finding.kind)
        .collect();
    assert!(
        kinds.contains(&"editorial_dc_mistranslation".to_string()),
        "expected editorial_dc_* finding, got {kinds:?}"
    );
}

#[tokio::test]
async fn h7_01_ru_full_routes_draft_bible_and_patch_judge_to_distinct_models() {
    let temp = tempfile::tempdir().expect("temp dir");
    let input = temp.path().join("h7-01.epub");
    let output = temp.path().join("h7-01.out.epub");
    let store_path = temp.path().join("h7-01.sqlite");
    build_epub_fixture(
        &input,
        "en",
        &[
            "Vashti said yes.".to_string(),
            "A lengthy bureaucratic report describes the routine work of the whole department."
                .to_string(),
        ],
    );

    let (draft_url, draft_requests, draft_server) =
        spawn_wave7_fixture(Wave7FixtureRole::Draft).await;
    let (bible_url, bible_requests, bible_server) =
        spawn_wave7_fixture(Wave7FixtureRole::Bible).await;
    let (review_url, review_requests, review_server) =
        spawn_wave7_fixture(Wave7FixtureRole::Review).await;

    let mut settings = TranslationProfile::V1Fast.resolve();
    settings.batch.enabled = false;
    settings.scheduler.concurrency = 1;
    settings.scheduler.max_attempts = 1;
    settings.provider.provider_max_attempts = 1;
    settings.provider.json_mode = bookforge_core::JsonMode::PromptOnly;

    let mut args = translate_args_with_preset(None);
    args.input = input.clone();
    args.out = Some(output.clone());
    args.language.source = Some("English".to_string());
    args.language.target = "Russian".to_string();
    args.provider.provider = "openai-compatible".to_string();
    args.provider.model = Some("draft-model".to_string());
    args.provider.base_url = Some(draft_url);
    args.provider.api_key_env = Some("OLLAMA_API_KEY".to_string());
    args.auto_bible = true;
    args.ru_full = true;
    args.decision_judge = false;
    args.validate_output = false;
    args.ui = crate::progress::UiMode::Quiet;
    args.bible_provider = Some("openai-compatible".to_string());
    args.bible_model = Some("bible-model".to_string());
    args.bible_base_url = Some(bible_url);
    args.bible_api_key_env = Some("OLLAMA_API_KEY".to_string());
    args.double_check_provider = Some("openai-compatible".to_string());
    args.double_check_model = Some("review-model".to_string());
    args.double_check_base_url = Some(review_url);
    args.double_check_api_key_env = Some("OLLAMA_API_KEY".to_string());
    let config = TranslationConfig {
        source_language: Some("English".to_string()),
        target_language: "Russian".to_string(),
        provider: "openai-compatible".to_string(),
        model: Some("draft-model".to_string()),
        concurrency: 1,
        max_attempts: 1,
        output: output.clone(),
    };
    let progress = Arc::new(RecordingProgressSink::default());
    let result = orchestration::run_openai_compatible_translation_with_store(
        &input,
        &config,
        &args.provider,
        &args,
        &settings,
        None,
        &tokio_util::sync::CancellationToken::new(),
        progress.clone(),
        Some(JobStore::open(&store_path).unwrap()),
    )
    .await;
    draft_server.abort();
    bible_server.abort();
    review_server.abort();
    result.expect("wave-7 routing pipeline should finish");

    let draft_requests = draft_requests.lock().unwrap().clone();
    let bible_requests = bible_requests.lock().unwrap().clone();
    let review_requests = review_requests.lock().unwrap().clone();

    assert!(
        !draft_requests.is_empty(),
        "draft endpoint must receive translation requests"
    );
    // BF-18 contract: the cheap draft model runs translation and the fast
    // queue for small case/gender fixes; verdicts and escalated fixes stay on
    // the explicitly configured review model.
    assert!(
        draft_requests
            .iter()
            .all(|(model, _)| model == "draft-model"),
        "draft endpoint must only carry draft-model traffic: {draft_requests:?}"
    );
    assert!(
        draft_requests
            .iter()
            .any(|(_, prompt)| prompt.contains("Return strict JSON patches only")),
        "fast-queue propose must go to draft-model: {draft_requests:?}"
    );
    assert!(
        draft_requests
            .iter()
            .all(|(_, prompt)| !prompt.contains("Return strict JSON verdict only")),
        "fast-queue verdict is escalated to review-model: {draft_requests:?}"
    );
    assert!(
        bible_requests
            .iter()
            .all(|(model, _)| model == "bible-model"),
        "Book Bible must use --bible-model: {bible_requests:?}"
    );
    assert!(
        !bible_requests.is_empty(),
        "Book Bible endpoint must receive a request"
    );
    assert!(
        review_requests
            .iter()
            .all(|(model, _)| model == "review-model"),
        "patch_judge must use --double-check-model: {review_requests:?}"
    );
    assert!(
        review_requests
            .iter()
            .any(|(_, prompt)| prompt.contains("Return strict JSON patches only")),
        "patch_judge propose missing: {review_requests:?}"
    );
    assert!(
        review_requests
            .iter()
            .any(|(_, prompt)| prompt.contains("Return strict JSON verdict only")),
        "patch_judge verdict missing: {review_requests:?}"
    );
}

fn build_minimal_docx_bytes() -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("[Content_Types].xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        )
        .unwrap();
        zip.start_file("word/document.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Hello DOCX.</w:t></w:r></w:p></w:body></w:document>"#,
        )
        .unwrap();
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

fn build_minimal_fb2_text() -> &'static str {
    r##"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info><author><first-name>Ivan</first-name></author><book-title>Format Book</book-title><lang>en</lang></title-info></description>
<body><section id="ch1"><title><p>Chapter One</p></title><p>Hello <emphasis>world</emphasis>.</p></section></body>
</FictionBook>"##
}

#[tokio::test]
async fn n8_07_08_translate_supports_fb2_txt_md_docx_inputs_and_outputs() {
    let temp = tempfile::tempdir().expect("temp dir");
    let dir = temp.path();
    let fb2_input = dir.join("book.fb2");
    fs::write(&fb2_input, build_minimal_fb2_text()).unwrap();

    let run_case = |label: &'static str, input: std::path::PathBuf, output: std::path::PathBuf| {
        let store_path = dir.join(format!("jobs-{label}.sqlite"));
        async move {
            let mut args = translate_args_with_preset(None);
            args.input = input.clone();
            args.out = Some(output.clone());
            args.language.source = Some("English".to_string());
            args.language.target = "Russian".to_string();
            args.provider.provider = "mock".to_string();
            args.provider.model = Some("mock-identity".to_string());
            let effective_provider = apply_provider_preset(&args.provider, args.provider_preset);
            let settings = resolve_settings(&args);
            let config = TranslationConfig {
                source_language: Some("English".to_string()),
                target_language: "Russian".to_string(),
                provider: "mock".to_string(),
                model: Some("mock-identity".to_string()),
                concurrency: settings.scheduler.concurrency,
                max_attempts: settings.scheduler.max_attempts,
                output: output.clone(),
            };
            let progress = Arc::new(RecordingProgressSink::default());
            orchestration::run_mock_translation_with_store(
                &input,
                &config,
                &effective_provider,
                &args,
                &settings,
                None,
                &tokio_util::sync::CancellationToken::new(),
                progress,
                Some(JobStore::open(&store_path).unwrap()),
            )
            .await
            .expect("mock translation should finish");
            output
        }
    };

    let fb2_out = run_case("fb2-fb2", fb2_input.clone(), dir.join("out.fb2")).await;
    let translated_fb2 = bookforge_epub::read_fb2(&fb2_out).expect("translated .fb2 readable");
    assert!(translated_fb2.metadata.title.as_deref() == Some("Format Book"));
    assert!(!translated_fb2.blocks.is_empty());
    let fb2_raw = fs::read_to_string(&fb2_out).unwrap();
    assert!(fb2_raw.contains("<emphasis>"), "{fb2_raw}");

    let epub_out = run_case("fb2-epub", fb2_input.clone(), dir.join("out.epub")).await;
    assert!(bookforge_epub::read_epub(&epub_out).is_ok());

    let txt_input = dir.join("book.txt");
    fs::write(
        &txt_input,
        "Chapter 1\nFirst paragraph.\n\n* * *\nSecond part paragraph.\n",
    )
    .unwrap();
    let txt_out = run_case("txt", txt_input, dir.join("out.txt")).await;
    let translated_txt = bookforge_epub::read_txt(&txt_out).expect("translated .txt readable");
    assert!(!translated_txt.blocks.is_empty());

    let md_input = dir.join("book.md");
    fs::write(
        &md_input,
        "# Heading\n\nParagraph text.\n\n```\ncode();\n```\n",
    )
    .unwrap();
    let md_out = run_case("md", md_input, dir.join("out.md")).await;
    let translated_md = bookforge_epub::read_markdown(&md_out).expect("translated .md readable");
    assert!(
        translated_md
            .blocks
            .iter()
            .any(|b| matches!(b.kind, bookforge_core::ir::BlockKind::Code))
    );

    let docx_input = dir.join("book.docx");
    fs::write(&docx_input, build_minimal_docx_bytes()).unwrap();
    let docx_out = run_case("docx", docx_input, dir.join("out.docx")).await;
    let translated_docx = bookforge_epub::read_docx(&docx_out).expect("translated .docx readable");
    assert!(!translated_docx.blocks.is_empty());
}
