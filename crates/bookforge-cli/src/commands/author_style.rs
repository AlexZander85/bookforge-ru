//! Resolve a book-scoped EN→RU profile without changing the user's style library.
use anyhow::{Context, Result};
use bookforge_core::{BookGenre, GlossaryScopeKind, StyleSheet, ir::Book};
use std::path::Path;

mod scan;

#[derive(Debug, Clone, Default, clap::Args)]
pub struct Options {
    /// Skip the local EN→RU author profile. Explicit style sheets still apply.
    #[arg(long)]
    pub no_author_style: bool,
    /// Dashboard identity of the original upload before conversion to EPUB.
    #[arg(long, hide = true)]
    pub author_style_source_sha256: Option<String>,
}

pub(crate) struct Request<'a> {
    pub book: &'a Book,
    pub path: &'a Path,
    pub source: Option<&'a str>,
    pub options: &'a Options,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct Summary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advice: Option<bookforge_llm::draft_advice::AdviceStats>,
    pub mode: &'static str,
    pub guidance: String,
    pub refrains: usize,
    pub sections: usize,
    pub sentences: Option<usize>,
    pub genre: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic: Option<Preview>,
}

impl Summary {
    fn status(mode: &'static str) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    fn from_sheet(mode: &'static str, sheet: &StyleSheet, sentences: Option<usize>) -> Self {
        Self {
            mode,
            guidance: sheet.free_text_instructions.clone().unwrap_or_default(),
            refrains: sheet.echo_exceptions.len(),
            sections: sheet
                .pov_map
                .iter()
                .map(|p| p.chapter_pattern.split('|').count())
                .sum(),
            sentences,
            genre: sheet.genre.map(BookGenre::as_str),
            advice: None,
            semantic: None,
        }
    }
}

fn catalog(dir: &Path, digest: &str) -> Result<Option<StyleSheet>> {
    anyhow::ensure!(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid author style identifier"
    );
    let path = dir.join("author-styles").join(format!("{digest}.toml"));
    if !path.try_exists()? {
        return Ok(None);
    }
    let sheet = super::style::read_style_file(&path).context("invalid local author style")?;
    let id = format!("style-{}", &digest[..16]);
    anyhow::ensure!(
        sheet.scope_kind == GlossaryScopeKind::Book
            && sheet.scope_id.as_deref() == Some(id.as_str())
            && bookforge_llm::is_russian_target(&sheet.target_language),
        "author style scope or target does not match the edition"
    );
    Ok(Some(sheet))
}

fn known(req: &Request<'_>) -> Result<Option<StyleSheet>> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("missing executable directory")?;
    let hash = match &req.options.author_style_source_sha256 {
        Some(id) => id.clone(),
        None => super::input_snapshot::sha256_file(req.path)?,
    };
    catalog(dir, &hash)
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Preview {
    tree_decisions: Vec<bookforge_ru_qa::syntax_parity::transfer::Decision>,
    citations: Vec<bookforge_ru_qa::literary::semantic::decisions::Citation>,
    memory: Vec<bookforge_ru_qa::literary::semantic::Thread>,
    memory_cue: Option<String>,
    profile: bookforge_ru_qa::literary::semantic::Profile,
    predicted_ru: bookforge_ru_qa::literary::semantic::bilingual::Forecast,
    chapter_hint: Option<(String, String)>,
    modes: std::collections::BTreeMap<&'static str, usize>,
    voices: Vec<bookforge_ru_qa::literary::semantic::Voice>,
    candidates: Vec<bookforge_ru_qa::literary::semantic::Term>,
}

pub(super) fn plan(
    book: &Book,
    morph: &bookforge_ru_qa::MorphEngine,
    parser: Option<&bookforge_ru_qa::ensyntax::Parser>,
    min: usize,
    max: usize,
) -> bookforge_ru_qa::literary::semantic::Plan {
    use bookforge_core::ir::BlockKind;
    use bookforge_epub::reader::{SectionRole, classify_section_role};
    let sections: std::collections::HashMap<_, _> = book
        .sections
        .iter()
        .filter(|s| classify_section_role(&s.href, None, s.title.as_deref()) == SectionRole::Body)
        .map(|s| (&s.id, s.href.as_str()))
        .collect();
    let mut planner = bookforge_ru_qa::literary::semantic::Planner::default();
    for (i, b) in book.blocks.iter().enumerate() {
        if !matches!(b.kind, BlockKind::Paragraph | BlockKind::Quote) {
            continue;
        }
        let Some(section) = sections.get(&b.section_id) else {
            continue;
        };
        planner.push(i, section, &super::ru_qa::block_text(b), morph);
    }
    planner.finish(morph, parser, min, max)
}

fn enrich(
    sheet: &mut StyleSheet,
    plan: &bookforge_ru_qa::literary::semantic::Plan,
) -> Option<(String, String)> {
    let mut budget = 135;
    let memory = plan.memory.iter().filter_map(|t| t.advice.as_ref());
    for card in plan.callbacks.iter().chain(memory.take(1)) {
        let size = card.source.len()
            + card
                .ru_guidance
                .as_deref()
                .unwrap_or_default()
                .chars()
                .count()
            + 40;
        let extra = budget < 135 && plan.memory.iter().any(|t| t.advice.as_ref() == Some(card));
        if (size <= budget || (extra && size <= 120))
            && !sheet
                .wordplay_and_allusions
                .iter()
                .any(|c| c.source.eq_ignore_ascii_case(&card.source))
        {
            sheet.wordplay_and_allusions.push(card.clone());
            budget = budget.saturating_sub(size);
        }
    }
    for cue in plan.guidance() {
        let n = cue.chars().count() + 1;
        if n > budget {
            continue;
        }
        let prior = sheet.free_text_instructions.get_or_insert_with(String::new);
        if !prior.is_empty() {
            prior.push(' ');
        }
        prior.push_str(&cue);
        budget -= n;
    }
    let mut shifts = plan
        .sections
        .iter()
        .filter_map(|s| {
            let shift = s.bilingual_shift.as_ref()?;
            let file = s.href.rsplit('/').next()?.to_ascii_lowercase();
            (file.contains("chapter")
                || file.starts_with("part")
                || file.starts_with("prologue")
                || file.starts_with("epilogue"))
            .then_some((s, shift))
        })
        .collect::<Vec<_>>();
    shifts.sort_by(|a, b| b.1.strength.total_cmp(&a.1.strength));
    let projected = shifts
        .into_iter()
        .map(|(section, shift)| (section, shift.cue, true));
    let prior = plan
        .sections
        .iter()
        .filter_map(|s| Some((s, s.cue?, false)));
    for (s, cue, is_projected) in projected.chain(prior) {
        let href = &s.href;
        let n = href.len() + cue.chars().count() + 16;
        if n > budget
            || href.is_empty()
            || !href
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
            || bookforge_core::style::active_pov_for_chapter(sheet, href).is_some()
        {
            continue;
        }
        sheet.pov_map.push(bookforge_core::style::PovRule {
            chapter_pattern: href.clone(),
            allowed_register_tone: Some(cue.into()),
            ..Default::default()
        });
        return is_projected.then(|| (href.clone(), cue.to_owned()));
    }
    None
}

pub(crate) fn apply(
    request: Option<Request<'_>>,
    target: &str,
    genre: Option<BookGenre>,
    manual: bool,
    sheets: &mut Vec<StyleSheet>,
) -> Result<Summary> {
    let Some(req) = request else {
        return Ok(Summary::status("off"));
    };
    if req.options.no_author_style || !bookforge_llm::is_russian_target(target) {
        return Ok(Summary::status("off"));
    }
    if manual
        || sheets
            .iter()
            .any(|s| s.scope_kind != GlossaryScopeKind::Global)
    {
        return Ok(Summary::status("manual"));
    }
    let explicit = req
        .source
        .filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("auto"));
    if explicit.is_some() && !bookforge_llm::draft_advice::english_source(explicit, None) {
        return Ok(Summary::status("language"));
    }
    let metadata = req
        .book
        .metadata
        .language
        .as_deref()
        .filter(|s| !matches!(s.trim(), "" | "und" | "auto"));
    let (mode, mut sheet, count) = if let Some(sheet) = known(&req)? {
        ("catalog", sheet, None)
    } else {
        if explicit.is_none()
            && metadata.is_some()
            && !bookforge_llm::draft_advice::english_source(None, metadata)
        {
            return Ok(Summary::status("language"));
        }
        let Some((sheet, n)) =
            scan::profile(req.book, genre, explicit.is_none() && metadata.is_none())?
        else {
            return Ok(Summary::status("insufficient"));
        };
        ("local", sheet, Some(n))
    };
    sheet.target_language = target.to_owned();
    if let Some(g) = genre {
        sheet.genre = Some(g);
    }
    let morph = bookforge_ru_qa::MorphEngine::bundled().map_err(anyhow::Error::msg)?;
    let parser = super::ru_qa::load_en_syntax(None);
    let plan = plan(req.book, &morph, parser.as_ref(), 3, 120);
    let chapter_hint = enrich(&mut sheet, &plan);
    sheet.voice.possessor_blocks = plan
        .tree_decisions
        .iter()
        .filter_map(|d| {
            req.book
                .blocks
                .get(d.block)
                .map(|b| (b.id.0.clone(), d.advice))
        })
        .collect();
    sheet.voice.citation_blocks = plan
        .citations
        .iter()
        .filter_map(|c| req.book.blocks.get(c.block))
        .map(|b| b.id.0.clone())
        .collect();
    let memory_cue = plan.memory.iter().find_map(|t| {
        let card = t.advice.as_ref()?;
        sheet
            .wordplay_and_allusions
            .contains(card)
            .then(|| t.source.clone())
    });
    let mut summary = Summary::from_sheet(mode, &sheet, count);
    summary.semantic = Some(Preview {
        tree_decisions: plan.tree_decisions,
        citations: plan.citations,
        memory: plan.memory,
        memory_cue,
        profile: plan.profile,
        predicted_ru: plan.predicted_ru,
        chapter_hint,
        modes: plan.modes,
        voices: plan.voices,
        candidates: plan.candidates,
    });
    sheets.push(sheet);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_use_a_local_profile_and_keep_explicit_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("story.txt");
        let text = "I remember my first evening by the sea. I remember my old friends in the village. I remember my way back home. ";
        std::fs::write(&path, text.repeat(13)).unwrap();
        let book = bookforge_epub::read_book(&path).unwrap();
        let opts = Options::default();
        let run = |source, manual, sheets| {
            let req = Request {
                book: &book,
                path: &path,
                source,
                options: &opts,
            };
            crate::commands::translate::compose_style("ru", None, None, Some(req), manual, sheets)
                .unwrap()
        };
        let auto = run(None, false, vec![]);
        assert_eq!(auto.author_style.mode, "local");
        assert!(auto.author_style.refrains > 0);
        let preview = auto.author_style.semantic.as_ref().unwrap();
        assert!(preview.profile.matched > 0);
        assert!(preview.predicted_ru.concreteness.is_some());
        assert!(!preview.modes.is_empty());
        assert_eq!(run(Some("de"), false, vec![]).author_style.mode, "language");
        let mut style = auto.run_config.as_ref().unwrap().sheet.clone().unwrap();
        style.strict_echo_guard = Some(true);
        style.echo_exceptions.push("Мелкий дождь".into());
        let rendered = bookforge_core::render_style_block(Some(&style));
        assert!(!rendered.contains("en:i remember"));
        assert!(rendered.contains("Мелкий дождь"));
        style.scope_kind = GlossaryScopeKind::Book;
        let existing = run(Some("en"), false, vec![style]);
        assert_eq!(existing.author_style.mode, "manual");
        let manual = run(Some("en"), true, vec![]);
        assert_eq!(manual.author_style.mode, "manual");
        assert_ne!(auto.fingerprint, manual.fingerprint);
    }

    #[test]
    fn memory_is_bounded_and_respects_an_editors_card() {
        use bookforge_ru_qa::literary::semantic::Planner;
        let m = bookforge_ru_qa::MorphEngine::bundled().unwrap();
        let mut p = Planner::default();
        p.push(0, "start", "They nicknamed her Cricket.", &m);
        p.push(1, "middle", "The rain stopped.", &m);
        p.push(2, "finale", "Cricket smiled.", &m);
        let plan = p.finish(&m, None, 3, 10);
        let mut sheet =
            bookforge_core::style::built_in_style_for_target_with_genre("ru", None).unwrap();
        enrich(&mut sheet, &plan);
        let rendered = bookforge_core::render_style_block(Some(&sheet));
        assert_eq!(rendered.matches("Cricket").count(), 1);
        assert!(!rendered.contains("finale"));
        let card = sheet.wordplay_and_allusions.last_mut().unwrap();
        card.source = "cricket".into();
        card.ru_guidance = Some("Сверчок".into());
        enrich(&mut sheet, &plan);
        let rendered = bookforge_core::render_style_block(Some(&sheet));
        assert!(rendered.contains("Сверчок"));
        assert!(!rendered.contains("Cricket"));
    }

    #[test]
    fn semantic_shift_is_scoped_and_preserves_existing_pov() {
        use bookforge_ru_qa::literary::semantic::Planner;
        let m = bookforge_ru_qa::MorphEngine::bundled().unwrap();
        let mut p = Planner::default();
        p.push(
            0,
            "chapter1.xhtml",
            &"A stone, a table, a chair, a door, a wall, a window. ".repeat(90),
            &m,
        );
        p.push(
            1,
            "chapter2.xhtml",
            &"An idea, a possibility, a theory, a problem, a concept, an opinion. ".repeat(120),
            &m,
        );
        let plan = p.finish(&m, None, 3, 10);
        let mut sheet =
            bookforge_core::style::built_in_style_for_target_with_genre("ru", None).unwrap();
        sheet.pov_map.push(bookforge_core::style::PovRule {
            chapter_pattern: "chapter2.xhtml".into(),
            allowed_register_tone: Some("Указание редактора".into()),
            ..Default::default()
        });
        let (href, cue) = enrich(&mut sheet, &plan).unwrap();
        assert_eq!(href, "chapter1.xhtml");
        assert!(!cue.contains(char::is_numeric));
        assert!(bookforge_core::render_style_block(Some(&sheet)).contains(&cue));
        assert!(enrich(&mut sheet, &plan).is_none());
        assert_eq!(sheet.pov_map.len(), 2);
        assert_eq!(
            sheet.pov_map[0].allowed_register_tone.as_deref(),
            Some("Указание редактора")
        );
        assert_eq!(
            sheet
                .pov_map
                .iter()
                .filter(|r| r.chapter_pattern == href)
                .count(),
            1
        );
    }

    #[test]
    fn edition_lookup_checks_scope_and_never_uses_the_filename() {
        let dir = tempfile::tempdir().unwrap();
        let digest = "a".repeat(64);
        let folder = dir.path().join("author-styles");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join(format!("{digest}.toml"));
        let text = "[meta]\nschema_version=1\ntarget_language='ru'\n[meta.scope]\nkind='book'\nid='style-aaaaaaaaaaaaaaaa'\n[free_text]\ninstructions='Test'";
        std::fs::write(&path, text).unwrap();
        assert_eq!(
            catalog(dir.path(), &digest)
                .unwrap()
                .unwrap()
                .free_text_instructions
                .as_deref(),
            Some("Test")
        );
        assert!(catalog(dir.path(), &"b".repeat(64)).unwrap().is_none());
        assert!(catalog(dir.path(), "../x").is_err());
        std::fs::write(&path, text.replace("style-a", "style-b")).unwrap();
        assert!(catalog(dir.path(), &digest).is_err());
    }
}
