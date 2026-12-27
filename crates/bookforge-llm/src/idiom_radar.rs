//! STYLE-07: `idiom_allusion_radar` — a pure-Rust pre-scan that turns raw
//! source blocks into a compact list of idiom/allusion/coinage candidates for
//! one cheap LLM pass (`~$0.01` per book).
//!
//! The radar combines:
//! 1. a static dictionary of ~300 English idiom/allusion triggers,
//! 2. hyphenated occasionalisms (`living-ness`, `bloody-handed`),
//! 3. repeated italic-marked phrases and repeated quoted phrases (`>= 2`).
//!
//! Each surviving hit becomes a `[phrase] → смысл/аллюзия → единая RU-адаптация`
//! card that the caller can feed into the glossary / a single cheap request.

use std::collections::HashMap;

use bookforge_core::ir::Block;
use bookforge_core::segment::Segment;
use bookforge_ru_qa::{
    IdiomAllusionReport, MorphEngine, RadarConfig, RadarKind as RuRadarKind,
    scan_idiom_allusion_radar,
};

use crate::provider::{
    AttemptPhase, CompletionRequest, LlmProvider, RequestMetadata, ResponseFormat,
};

/// Static English idiom/allusion trigger dictionary (~300 entries).
pub const IDIOM_TRIGGERS: &[&str] = &[
    "a blessing in disguise",
    "a dime a dozen",
    "a drop in the ocean",
    "a shot in the dark",
    "a wolf in sheep's clothing",
    "above board",
    "ace in the hole",
    "achilles heel",
    "across the board",
    "against the clock",
    "against the grain",
    "ahead of the curve",
    "all ears",
    "all hands on deck",
    "all in all",
    "all the rage",
    "all thumbs",
    "an arm and a leg",
    "an axe to grind",
    "an uphill battle",
    "apple of discord",
    "apple of my eye",
    "armed to the teeth",
    "around the clock",
    "as the crow flies",
    "at a crossroads",
    "at death's door",
    "at face value",
    "at loggerheads",
    "at loose ends",
    "at odds",
    "at the drop of a hat",
    "at the end of the day",
    "at the helm",
    "at wit's end",
    "back to square one",
    "back to the drawing board",
    "backseat driver",
    "bad blood",
    "baptism by fire",
    "bark up the wrong tree",
    "bated breath",
    "battle royale",
    "be all and end all",
    "beat around the bush",
    "beat the clock",
    "beat the odds",
    "beating a dead horse",
    "bed of roses",
    "beg the question",
    "behind closed doors",
    "behind the eight ball",
    "behind the scenes",
    "bend over backwards",
    "best of both worlds",
    "best-kept secret",
    "better late than never",
    "between a rock and a hard place",
    "between the lines",
    "beyond a shadow of a doubt",
    "beyond the pale",
    "big fish in a small pond",
    "bird in the hand",
    "birds of a feather",
    "bite the bullet",
    "bite the dust",
    "bite the hand that feeds",
    "bitter pill",
    "black sheep",
    "blank check",
    "blast from the past",
    "blaze a trail",
    "blind leading the blind",
    "blood is thicker than water",
    "blood, sweat, and tears",
    "bloody-handed",
    "blow off steam",
    "blow the whistle",
    "blue moon",
    "bone of contention",
    "bone to pick",
    "born with a silver spoon",
    "bottleneck",
    "bottom line",
    "brain drain",
    "brass tacks",
    "bread and butter",
    "break a leg",
    "break even",
    "break new ground",
    "break the ice",
    "break the mold",
    "break the news",
    "breathe down one's neck",
    "brick by brick",
    "bring home the bacon",
    "bring to light",
    "bring to the table",
    "broad strokes",
    "broken record",
    "brush off",
    "brush up on",
    "buck stops here",
    "bucket list",
    "buckle down",
    "build bridges",
    "bull in a china shop",
    "burn bridges",
    "burn the candle at both ends",
    "burn the midnight oil",
    "bury the hatchet",
    "butterflies in one's stomach",
    "by and large",
    "by the book",
    "by the skin of one's teeth",
    "call a spade a spade",
    "call it a day",
    "call the shots",
    "calm before the storm",
    "can of worms",
    "can't hold a candle",
    "can't judge a book",
    "cap in hand",
    "card up one's sleeve",
    "carry the day",
    "carry the torch",
    "carry weight",
    "cast the first stone",
    "castle in the air",
    "cat got your tongue",
    "cat's out of the bag",
    "catch 22",
    "caught red-handed",
    "chalk it up",
    "change of heart",
    "change one's tune",
    "change the game",
    "chapter and verse",
    "chase one's tail",
    "cheap shot",
    "checkered past",
    "chew the fat",
    "chicken out",
    "child's play",
    "chip off the old block",
    "chip on one's shoulder",
    "chomping at the bit",
    "circle back",
    "clean slate",
    "clear as day",
    "clear the air",
    "clear the decks",
    "climb the ladder",
    "clip someone's wings",
    "close call",
    "close the book",
    "cloud nine",
    "coast is clear",
    "cold feet",
    "cold shoulder",
    "come apart at the seams",
    "come full circle",
    "come hell or high water",
    "come out of the woodwork",
    "come rain or shine",
    "come to grips",
    "come to light",
    "come to terms",
    "cook the books",
    "cool as a cucumber",
    "cool one's heels",
    "corner the market",
    "count one's chickens",
    "cover all bases",
    "cover one's tracks",
    "crack the code",
    "cross the line",
    "cross the rubicon",
    "cry over spilled milk",
    "cry wolf",
    "crystal clear",
    "curiosity killed the cat",
    "cut a deal",
    "cut and dried",
    "cut corners",
    "cut from a different cloth",
    "cut one's losses",
    "cut one's teeth",
    "cut the mustard",
    "cut to the chase",
    "dark horse",
    "dead as a doornail",
    "dead in the water",
    "dead ringer",
    "dead to rights",
    "deaf ears",
    "deal breaker",
    "deal with the devil",
    "deep pockets",
    "devil's advocate",
    "devil is in the details",
    "diamond in the rough",
    "dig one's heels in",
    "dodge a bullet",
    "dog days",
    "dog eat dog",
    "don't count your chickens",
    "don't look a gift horse",
    "double-edged sword",
    "down and out",
    "down in the dumps",
    "down the drain",
    "down the line",
    "down the rabbit hole",
    "down to earth",
    "down to the wire",
    "drag one's feet",
    "drag through the mud",
    "draw a blank",
    "draw the line",
    "dressed to kill",
    "dressed to the nines",
    "drive a wedge",
    "drive someone up the wall",
    "drop a bombshell",
    "drop in the bucket",
    "drop the ball",
    "dry run",
    "ducks in a row",
    "dull as dishwater",
    "dust settles",
    "ear to the ground",
    "early bird",
    "earn one's stripes",
    "easy as pie",
    "easy come easy go",
    "eat crow",
    "eat one's heart out",
    "elbow room",
    "elephant in the room",
    "empty nest",
    "end of an era",
    "end of the rope",
    "etched in stone",
    "even keel",
    "every cloud has a silver lining",
    "every inch",
    "extreme prejudice",
    "eye for an eye",
    "eye of the storm",
    "eye to eye",
    "face the music",
    "fair and square",
    "fair game",
    "fall apart",
    "fall flat",
    "fall from grace",
    "fall on hard times",
    "fall out of favor",
    "fall through the cracks",
    "famous last words",
    "far cry",
    "fast and loose",
    "feather in one's cap",
    "feast or famine",
    "feel the pinch",
    "fend for oneself",
    "few and far between",
    "fifth wheel",
    "fight fire with fire",
    "fight tooth and nail",
    "figure of speech",
    "fill someone's shoes",
    "fine line",
    "finger on the pulse",
    "fire in one's belly",
    "first and foremost",
    "first come first served",
    "fish out of water",
    "fit the bill",
    "flesh and blood",
    "flesh out",
    "flip the script",
    "fly by night",
    "fly in the face",
    "fly off the handle",
    "fly on the wall",
    "follow suit",
    "food for thought",
    "foot in the door",
    "foot the bill",
    "for a song",
    "for better or worse",
    "for the birds",
    "for the record",
    "for the time being",
    "force of habit",
    "fork in the road",
    "from scratch",
    "from the get-go",
    "from the horse's mouth",
    "from the ground up",
    "full court press",
    "full of beans",
    "full steam ahead",
    "gain ground",
    "game changer",
    "get a grip",
    "get a second wind",
    "get away with murder",
    "get cold feet",
    "get cracking",
    "get down to business",
    "get even",
    "get in on the ground floor",
    "get into hot water",
    "get off the ground",
    "get one's act together",
    "get one's feet wet",
    "get one's goat",
    "get one's hands dirty",
    "get out of hand",
    "get the ball rolling",
    "get the better of",
    "get the boot",
    "get the hang of",
    "get the picture",
    "get the runaround",
    "get the short end",
    "get the upper hand",
    "get to the bottom",
    "get to the point",
    "get wind of",
    "gift of gab",
    "gild the lily",
    "give a wide berth",
    "give and take",
    "give credit",
    "give lip service",
    "give someone the cold shoulder",
    "give the green light",
    "give the slip",
    "give up the ghost",
    "gloves are off",
    "go against the grain",
    "go along for the ride",
    "go bananas",
    "go belly up",
    "go down in flames",
    "go down swinging",
    "go dutch",
    "go for broke",
    "go for the jugular",
    "go off the deep end",
    "go off the rails",
    "go out on a limb",
    "go overboard",
    "go pear-shaped",
    "go rogue",
    "go south",
    "go the distance",
    "go the extra mile",
    "go through the motions",
    "go to bat",
    "go to pieces",
    "go to the mat",
    "go viral",
    "go with the flow",
    "golden handcuffs",
    "golden parachute",
    "good riddance",
    "good samaritan",
    "grain of salt",
    "grasp at straws",
    "gravy train",
    "gray area",
    "great minds think alike",
    "green around the gills",
    "green light",
    "green-eyed monster",
    "house always wins",
    "no ears for",
    "rocket science",
    "playing catch-up",
    "telltale heart",
    "skeleton crew",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadarKind {
    IdiomTrigger,
    HyphenatedCoinage,
    RepeatedItalic,
    RepeatedQuote,
}

impl RadarKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IdiomTrigger => "idiom",
            Self::HyphenatedCoinage => "hyphenated",
            Self::RepeatedItalic => "italic",
            Self::RepeatedQuote => "quote",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdiomRadarHit {
    pub phrase: String,
    pub kind: RadarKind,
    pub count: usize,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdiomRadarReport {
    pub hits: Vec<IdiomRadarHit>,
    pub source_chars: usize,
}

impl IdiomRadarReport {
    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    /// Compact prompt for one cheap LLM pass: each card asks for a single
    /// approved Russian adaptation of the phrase/allusion.
    pub fn prompt(&self) -> String {
        render_idiom_radar_prompt(&self.hits)
    }
}

/// Scan source blocks (pure Rust, `< 0.1s` for a novel) for idiom triggers,
/// hyphenated occasionalisms, and repeated italics/quotes.
pub fn scan_idiom_allusions(blocks: &[Block]) -> IdiomRadarReport {
    let mut full_text = String::new();
    let mut hyphenated: HashMap<String, usize> = HashMap::new();
    let mut italics: HashMap<String, usize> = HashMap::new();
    let mut quotes: HashMap<String, usize> = HashMap::new();
    let mut source_chars = 0usize;

    for block in blocks {
        let plain = block_text(block);
        source_chars += plain.chars().count();
        full_text.push_str(&plain);
        full_text.push('\n');
        collect_hyphenated(&plain, &mut hyphenated);
        collect_quotes(&plain, &mut quotes);
        collect_italics(block, &mut italics);
    }

    let lowered = full_text.to_lowercase();
    let mut hits: Vec<IdiomRadarHit> = Vec::new();
    for trigger in IDIOM_TRIGGERS {
        let count = count_phrase_occurrences(&lowered, trigger);
        if count == 0 {
            continue;
        }
        hits.push(IdiomRadarHit {
            phrase: (*trigger).to_string(),
            kind: RadarKind::IdiomTrigger,
            count,
            note: Some("идиома/аллюзия: подбери живую русскую адаптацию".to_string()),
        });
    }
    for (phrase, count) in hyphenated {
        if count >= 1 {
            hits.push(IdiomRadarHit {
                phrase,
                kind: RadarKind::HyphenatedCoinage,
                count,
                note: Some("дефисный неологизм: единый русский эквивалент".to_string()),
            });
        }
    }
    for (phrase, count) in italics {
        if count >= 2 {
            hits.push(IdiomRadarHit {
                phrase,
                kind: RadarKind::RepeatedItalic,
                count,
                note: Some("повторяющийся курсив: термин или рефрен".to_string()),
            });
        }
    }
    for (phrase, count) in quotes {
        if count >= 2 {
            hits.push(IdiomRadarHit {
                phrase,
                kind: RadarKind::RepeatedQuote,
                count,
                note: Some("повторяющаяся цитата: перевести единообразно".to_string()),
            });
        }
    }

    hits.sort_by(|left, right| {
        kind_priority(left.kind)
            .cmp(&kind_priority(right.kind))
            .then_with(|| right.count.cmp(&left.count))
            .then_with(|| left.phrase.cmp(&right.phrase))
    });
    hits.truncate(80);

    IdiomRadarReport { hits, source_chars }
}

/// Render cards in the `[phrase] → смысл/аллюзия → единая RU-адаптация` shape.
pub fn render_idiom_radar_prompt(hits: &[IdiomRadarHit]) -> String {
    if hits.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "IDIOM / ALLUSION RADAR (one cheap pass): для каждой карточки дай единый русский вариант и внеси его в glossary:\n",
    );
    for hit in hits {
        let note = hit
            .note
            .as_deref()
            .unwrap_or("смысл/аллюзия: подбери единую RU-адаптацию");
        out.push_str(&format!(
            "- [{}] ({}, {}x) → {} → единая RU-адаптация\n",
            hit.phrase,
            hit.kind.as_str(),
            hit.count,
            note
        ));
    }
    out
}

fn kind_priority(kind: RadarKind) -> u8 {
    match kind {
        RadarKind::IdiomTrigger => 0,
        RadarKind::RepeatedItalic => 1,
        RadarKind::RepeatedQuote => 2,
        RadarKind::HyphenatedCoinage => 3,
    }
}

fn block_text(block: &Block) -> String {
    block
        .text_runs
        .iter()
        .map(|run| run.text.as_str())
        .collect()
}

fn collect_hyphenated(text: &str, counts: &mut HashMap<String, usize>) {
    for token in text.split(|ch: char| !(ch.is_alphanumeric() || ch == '-' || ch == '’')) {
        let token = token.trim_matches('-');
        if !token.contains('-') {
            continue;
        }
        let alphabetic = token.chars().filter(|ch| ch.is_alphabetic()).count();
        if alphabetic < 5 {
            continue;
        }
        if !token
            .split('-')
            .all(|part| part.chars().filter(|ch| ch.is_alphabetic()).count() >= 2)
        {
            continue;
        }
        *counts.entry(token.to_lowercase()).or_insert(0) += 1;
    }
}

fn collect_italics(block: &Block, counts: &mut HashMap<String, usize>) {
    if block.inline_marks.is_empty() {
        return;
    }
    let marked = block_text(block);
    for mark in &block.inline_marks {
        let kind = mark.kind.to_ascii_lowercase();
        if kind != "em" && kind != "i" {
            continue;
        }
        let open = format!("<{}>", mark.id);
        let close = format!("</{}>", mark.id);
        let Some(start) = marked.find(&open) else {
            continue;
        };
        let rest = &marked[start + open.len()..];
        let Some(end) = rest.find(&close) else {
            continue;
        };
        let inner = rest[..end].trim();
        let chars = inner.chars().count();
        if (2..=80).contains(&chars) {
            *counts.entry(inner.to_lowercase()).or_insert(0) += 1;
        }
    }
}

fn collect_quotes(text: &str, counts: &mut HashMap<String, usize>) {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let close = match chars[index] {
            '«' => Some('»'),
            '“' | '„' => Some('”'),
            '"' => Some('"'),
            _ => None,
        };
        let Some(close) = close else {
            index += 1;
            continue;
        };
        let start = index + 1;
        let mut end = start;
        while end < chars.len() && chars[end] != close {
            end += 1;
        }
        if end >= chars.len() {
            break;
        }
        let inner = chars[start..end].iter().collect::<String>();
        let trimmed = inner.trim();
        let len = trimmed.chars().count();
        if (3..=80).contains(&len) {
            *counts.entry(trimmed.to_lowercase()).or_insert(0) += 1;
        }
        index = end + 1;
    }
}

fn count_phrase_occurrences(lowered_haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut offset = 0usize;
    while let Some(relative) = lowered_haystack[offset..].find(needle) {
        let start = offset + relative;
        let end = start + needle.len();
        let before_ok = lowered_haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric());
        let after_ok = lowered_haystack[end..]
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_alphanumeric());
        if before_ok && after_ok {
            count += 1;
        }
        offset = end;
    }
    count
}

/// STYLE-07: run the shared `bookforge_ru_qa::scan_idiom_allusion_radar`
/// pre-scan over the book's source blocks (uses the bundled EN/RU dictionary).
pub fn scan_radar_from_blocks(blocks: &[Block]) -> Option<IdiomAllusionReport> {
    let morph = MorphEngine::bundled().ok()?;
    let mut text = String::new();
    for block in blocks {
        for run in &block.text_runs {
            text.push_str(&run.text);
        }
        text.push('\n');
    }
    Some(scan_idiom_allusion_radar(
        &text,
        &morph,
        &RadarConfig::default(),
    ))
}

/// One pre-flight idiom/allusion hint card for a segment prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarCard {
    pub term: String,
    pub kind: String,
    pub guidance: String,
}

fn radar_system_prompt() -> String {
    "You prepare a Russian literary adaptation table for idioms, allusions, recurring italics, quoted slang, and neologisms. For every term return ONE short natural Russian adaptation. Return strict JSON only: {\"adaptations\":[{\"term\":\"...\",\"ru\":\"...\"}]}.".to_string()
}

fn parse_radar_adaptations(content: &str) -> HashMap<String, String> {
    let trimmed = content
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let start = trimmed.find('{').unwrap_or(0);
    let end = trimmed.rfind('}').map(|i| i + 1).unwrap_or(trimmed.len());
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&trimmed[start..end]) else {
        return HashMap::new();
    };
    let Some(items) = value.get("adaptations").and_then(|v| v.as_array()) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for item in items {
        let term = item
            .get("term")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let ru = item
            .get("ru")
            .or_else(|| item.get("adaptation"))
            .or_else(|| item.get("target"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !term.is_empty() && !ru.is_empty() {
            map.insert(term, ru);
        }
    }
    map
}

fn radar_kind_label(kind: RuRadarKind) -> &'static str {
    match kind {
        RuRadarKind::IdiomAllusion => "idiom",
        RuRadarKind::RecurringItalic => "italic",
        RuRadarKind::RecurringQuoted => "quoted",
        RuRadarKind::Neologism => "neologism",
    }
}

pub(crate) fn global_digest(report: &IdiomAllusionReport, limit: usize) -> String {
    // A chapter-local meaning must not become a glossary requirement for the entire book.
    let mut global = report.clone();
    global
        .hits
        .retain(|h| !bookforge_ru_qa::idiom_sense::spectrum::contextual(&h.term));
    global.format_for_bible(limit)
}

/// STYLE-07: one cheap pre-translation LLM call that fills a single Russian
/// adaptation per radar hit. Falls back to the radar's own built-in hints when
/// the call fails or returns nothing parseable.
pub async fn calibrate_radar_cards<P: LlmProvider>(
    provider: &P,
    report: &IdiomAllusionReport,
) -> Vec<RadarCard> {
    if report.hits.is_empty() {
        return Vec::new();
    }
    let digest = global_digest(report, 6_000);
    let mut adaptations = HashMap::new();
    if !digest.trim().is_empty() {
        let user = format!(
            "{digest}\n\nFor every term above return exactly one short natural Russian adaptation; copy `term` verbatim."
        );
        let request = CompletionRequest {
            system: radar_system_prompt(),
            user,
            response_format: ResponseFormat::Json,
            temperature: 0.1,
            max_output_tokens: Some(3_000),
            metadata: RequestMetadata {
                prompt_template: Some("idiom_radar".to_string()),
                phase: Some(AttemptPhase::Primary),
                segment_id: Some("idiom_radar".to_string()),
                batch_id: Some("idiom_radar".to_string()),
                ..RequestMetadata::default()
            },
        };
        if let Ok(response) = provider.complete(request).await {
            adaptations = parse_radar_adaptations(&response.content);
        }
    }
    let mut cards = Vec::new();
    for hit in &report.hits {
        let key = hit.term.trim().to_lowercase();
        let guidance = adaptations
            .get(&key)
            .cloned()
            .or_else(|| hit.hint_ru.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "единый живой русский вариант".to_string());
        cards.push(RadarCard {
            term: hit.term.trim().to_string(),
            kind: radar_kind_label(hit.kind).to_string(),
            guidance,
        });
    }
    cards
}

pub(crate) fn ambiguous_meanings(label: &str) -> Option<&'static str> {
    match label {
        "in the dark" => Some("«В темноте» или «в неведении»? Проверь контекст."),
        "green light" => Some("Различай зелёный свет и разрешение действовать."),
        "kick the bucket" => Some("По контексту — пнуть ведро или «сыграть в ящик»."),
        _ => None,
    }
}

/// Distribute radar cards to the exact segments whose source contains the
/// term (case-insensitive), capped per segment so prompts stay compact.
pub fn radar_hints_by_segment(
    segments: &[Segment],
    cards: &[RadarCard],
) -> HashMap<String, String> {
    let mut hints: HashMap<String, String> = HashMap::new();
    if cards.is_empty() {
        return hints;
    }
    let lowered_cards: Vec<(String, &RadarCard)> = cards
        .iter()
        .map(|card| (card.term.to_lowercase(), card))
        .filter(|(term, _)| !term.is_empty())
        .collect();
    let variants = cards.iter().any(|card| card.kind == "idiom");
    use bookforge_ru_qa::idiom_sense::{EMBEDDED, spectrum};
    for segment in segments {
        let clean = bookforge_core::marker::strip_marker_tokens(&segment.source.text);
        let source_lower = clean.to_lowercase();
        if source_lower.is_empty() {
            continue;
        }
        let labels: std::collections::HashSet<_> = if variants {
            bookforge_ru_qa::idiom_allusion_radar::local_matches(&clean)
                .map(|(label, _, _)| label.to_lowercase())
                .collect()
        } else {
            Default::default()
        };
        let mut lines = Vec::new();
        let local = if labels.iter().any(|term| spectrum::policy(term).is_some()) {
            spectrum::scan(&clean, EMBEDDED)
        } else {
            Vec::new()
        };
        for (term, card) in &lowered_cards {
            if count_phrase_occurrences(&source_lower, term) > 0
                || (card.kind == "idiom" && labels.contains(term))
            {
                let guidance = if spectrum::contextual(term) {
                    let Some(resolved) = local.iter().find(|r| r.label.eq_ignore_ascii_case(term))
                    else {
                        continue;
                    };
                    resolved.hint.as_str()
                } else if let Some(play) = local.iter().find(|r| {
                    r.label.eq_ignore_ascii_case(term) && r.sense == spectrum::Reading::Wordplay
                }) {
                    play.hint.as_str()
                } else if card.kind == "idiom" {
                    ambiguous_meanings(term).unwrap_or(&card.guidance)
                } else {
                    &card.guidance
                };
                lines.push(format!("[{} ({})] → {}", card.term, card.kind, guidance));
                if lines.len() >= 8 {
                    break;
                }
            }
        }
        if !lines.is_empty() {
            hints.insert(
                segment.id.0.clone(),
                format!(
                    "Idiom/allusion radar cards for this segment (use them consistently):\n{}",
                    lines.join("\n")
                ),
            );
        }
    }
    hints
}

/// Helper used by callers/tests to prove the radar prompt is one compact call.
pub fn radar_call_prompt(report: &IdiomAllusionReport) -> (String, String) {
    (
        radar_system_prompt(),
        format!(
            "{}\n\nFor every term above return exactly one short natural Russian adaptation; copy `term` verbatim.",
            global_digest(report, 6_000)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookforge_core::ir::{Block, BlockId, BlockKind, DomPath, InlineMark, TextRun};

    fn block(text: &str) -> Block {
        Block {
            id: BlockId("b".to_string()),
            section_id: bookforge_core::ir::SectionId("s".to_string()),
            kind: BlockKind::Paragraph,
            dom_path: DomPath(vec![0]),
            text_runs: vec![TextRun {
                id: "r0".to_string(),
                text: text.to_string(),
            }],
            inline_marks: Vec::new(),
            protected_spans: Vec::new(),
            token_estimate: 1,
        }
    }

    #[test]
    fn dictionary_covers_250_to_400_triggers() {
        let unique: std::collections::HashSet<&str> = IDIOM_TRIGGERS.iter().copied().collect();
        assert!(
            (250..=400).contains(&unique.len()),
            "unique triggers = {}",
            unique.len()
        );
        assert_eq!(
            unique.len(),
            IDIOM_TRIGGERS.len(),
            "dictionary has duplicates"
        );
    }

    #[test]
    fn scans_idioms_hyphenated_italics_and_quotes() {
        let mut italic = block("The <m0>living-ness</m0> of the <m1>canopy</m1> matters.");
        italic.inline_marks = vec![
            InlineMark {
                id: "m0".to_string(),
                kind: "em".to_string(),
            },
            InlineMark {
                id: "m1".to_string(),
                kind: "em".to_string(),
            },
        ];
        let blocks = vec![
            block("They cut corners and promised the house always wins."),
            block("The canopy matters."),
            block("He said «extreme prejudice» and «extreme prejudice» again."),
        ];
        let report = scan_idiom_allusions(&blocks);
        assert!(report.hits.iter().any(|h| h.phrase == "cut corners"));
        assert!(report.hits.iter().any(|h| h.phrase == "house always wins"));
        let repeated_italic = scan_idiom_allusions(&[italic.clone(), italic]);
        assert!(repeated_italic.hits.iter().any(|h| {
            h.kind == RadarKind::RepeatedItalic && h.phrase == "living-ness" && h.count >= 2
        }));
        assert!(
            report
                .hits
                .iter()
                .any(|h| { h.kind == RadarKind::RepeatedQuote && h.phrase == "extreme prejudice" })
        );
        let prompt = report.prompt();
        assert!(prompt.contains("[cut corners]"));
        assert!(prompt.contains("единая RU-адаптация"));
    }

    #[test]
    fn contextual_idioms_are_excluded_from_global_calibration() {
        let r = scan_radar_from_blocks(&[block(
            "They kept us in the dark. The green light flickered. We studied rocket science. They took it for granted.",
        )])
        .unwrap();
        assert!(r.hits.iter().any(|h| h.term == "in the dark"));
        let digest = global_digest(&r, 6000);
        assert!(!digest.contains("in the dark") && !digest.contains("green light"));
        assert!(!digest.contains("rocket science"));
        assert!(digest.contains("take it for granted"));
    }

    #[test]
    fn empty_text_produces_no_prompt() {
        let report = scan_idiom_allusions(&[]);
        assert!(report.is_empty());
        assert!(report.prompt().is_empty());
    }

    #[test]
    fn style_07_parses_adaptation_table_and_builds_single_call_prompt() {
        let map = parse_radar_adaptations(
            r#"{"adaptations":[{"term":"Cut Corners","ru":"срезать углы"}]}"#,
        );
        assert_eq!(
            map.get("cut corners").map(String::as_str),
            Some("срезать углы")
        );
        let report = IdiomAllusionReport {
            hits: Vec::new(),
            idiom_count: 0,
            italic_count: 0,
            quoted_count: 0,
            neologism_count: 0,
        };
        let (system, user) = radar_call_prompt(&report);
        assert!(system.contains("adaptations"));
        assert!(user.contains("copy `term` verbatim"));
    }
}
