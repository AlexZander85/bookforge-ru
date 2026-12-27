pub mod batch;
pub mod book_bible;
mod budget;
pub mod concurrency;
pub mod double_check;
pub mod draft_advice;
pub mod editorial_review;
pub mod gemini_decisions;
pub mod glossary_proposal;
pub mod heading_tm;
pub mod idiom_radar;
pub mod latency;
pub mod multi_key;
pub mod patch_judge;
pub mod pilot;
pub mod prompt;
pub mod provider;
pub mod provider_dialects;
pub mod qa_batch;
pub mod rate_controller;
pub mod ru_prompts;
pub mod scheduler;
pub mod semantic_judge;
pub mod style_card;
pub mod telemetry;
mod validation;

pub use batch::{
    BatchItemFailure, BatchItemTranslation, BatchKind, BatchMode, BatchSizer,
    BatchTranslationResult, TranslationBatch, TranslationBatchItem, block_mismatch_findings,
    blocking_source_copy_error, build_translation_batches, collect_repair_items,
    parse_batch_response, repack_batches_for_prompt_overhead, split_batch,
    translate_batches_with_callback, translate_batches_with_control,
};
pub use book_bible::{
    BookBibleConfig, BookBibleEntity, BookBibleGlossaryTerm, BookBibleProposal, BookBibleReport,
    BookBibleStyle, build_book_bible_digest, generate_book_bible,
};
pub use budget::{
    RenderedPrimaryEstimate, estimate_rendered_primary_requests, estimate_with_advice,
};
pub use concurrency::{AdaptiveLimiter, PauseSignal, PauseState};
pub use double_check::{
    CorrectionItem, CorrectionRecord, CorrectionStatus, DoubleCheckItem, run_double_check,
};
pub use editorial_review::{
    ConsistencyRule, EditorialFinding, EditorialProgressCallback, EditorialReviewConfig,
    EditorialReviewProgress, EditorialReviewReport, run_editorial_review,
    validate_suggested_translation,
};
pub use gemini_decisions::{
    DECISIONS_ENDPOINT, DEFAULT_DECISION_MODEL, DecisionAnswer, DecisionResponse, DecisionUsage,
    FREE_TIER_TPM_PER_KEY, GeminiDecisionClient, TranslationDecisionReport,
    build_gemini_http_client, decision_contract_fallback_reason, resolve_gemini_proxy,
};
pub use glossary_proposal::{
    GLOSSARY_PROPOSAL_PROMPT_NAME, GLOSSARY_PROPOSAL_PROMPT_VERSION, GlossaryProposal,
    GlossaryProposalInput, GlossaryProposalPolicy, GlossaryProposalRun,
    propose_glossary_renderings,
};
pub use multi_key::{
    AcquireOutcome, CircuitState, ClassifiedError, DiscoveredKeyMeta, EffectiveKeyLimits,
    GEMINI_FREE_TIER_TPM_PER_KEY, GEMINI_HELIUM_MODEL_ENV, GEMINI_HELIUM_RPD_PER_KEY,
    GEMINI_HELIUM_RPM_PER_KEY, GEMINI_HELIUM_TPM_PER_KEY, KeyErrorClass, KeyManagerV106,
    KeyPoolConfig, KeyPoolSnapshot, KeySecret, ModelLimitProfile, MultiKeyProvider,
    QuotaFallbackProvider, classify_key_error, discover_gemini_keys_from_env,
    estimate_request_tokens_pessimistic, gemini_free_tier_pool_config, gemini_helium_pool_config,
    is_daily_quota_error, parse_retry_after_seconds, resolve_gemini_helium_model,
};
pub use patch_judge::{
    BlockPatchProposal, EditorialPatch, JudgeVerdict, PatchApplyResult, PatchJudgeBlock,
    PatchOutcome, PatchProposalBlock, PatchStatus, apply_verified_patches,
    apply_verified_patches_with_verdicts, build_judge_patch_prompt,
    build_judge_patch_prompt_with_context, build_judge_patches_batch_prompt,
    build_propose_patches_batch_prompt, build_propose_patches_prompt, parse_batched_judge_verdicts,
    parse_batched_patches, parse_judge_verdict, parse_patches, patch_context_window,
};
pub use prompt::{PromptLibrary, PromptTemplate, Rendered, Substitutions};
pub use ru_prompts::{
    BookGenre, default_temperature_for_target, inject_ru_system_addendum,
    inject_ru_system_addendum_for_genre, is_russian_target, russian_system_addendum,
    russian_system_addendum_for_genre,
};
pub use semantic_judge::{
    SEMANTIC_JUDGE_SYSTEM, SemanticVerdict, build_semantic_judge_user, judge_pair_semantic,
    parse_semantic_verdict,
};

pub fn is_quota_exhausted_error(err: &LlmError) -> bool {
    err.to_string().contains("QUOTA_EXHAUSTED:")
}
pub use provider::{
    AttemptPhase, CompletionRequest, CompletionResponse, FinishReason, LlmError, LlmProvider,
    MockMode, MockProvider, OpenAiCompatibleConfig, OpenAiCompatibleProvider, ProviderCapabilities,
    RequestMetadata, ResponseFormat, WireAttemptFinish, WireAttemptObserver, WireAttemptOutcome,
    WireAttemptStart, model_is_dedicated_reasoner_id, model_ships_with_thinking,
};
pub use provider_dialects::WireDialect;
pub use qa_batch::{qa_segments_parallel, qa_segments_parallel_with_max_output_tokens};
pub use rate_controller::{
    ProviderRateController, RateControllerConfig, RequestObservation, RequestStatus,
};
pub use scheduler::{
    CompletedContext, ContextRegistry, ContextRunConfig, EngineRuntimeSettings, EntityRunConfig,
    GlossaryRunConfig, QaIssue, QaSegmentReview, SegmentTranslation, StyleRunConfig,
    TranslationRunConfig, qa_segments, translate_segments, translate_segments_with_callback,
    translate_segments_with_control,
};
pub use telemetry::{TelemetryLog, telemetry_summary};
pub use validation::should_validate_source_copy;
