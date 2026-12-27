//! Pre-draft EN idiom, literary allusion, recurring italic/quoted euphemism,
//! and neologism radar for `bookforge-ru-qa`.
//!
//! Pure Rust (uses bundled `enmorph` + `regex`, zero API calls). Designed to
//! feed Book Bible generation and per-segment translation prompts BEFORE the
//! first draft is generated.

use crate::morph_qa::MorphEngine;
use enmorph::Source as EnSource;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadarKind {
    /// Known English idiom, proverb, literary allusion, or false-friend collocation.
    IdiomAllusion,
    /// Repeated italic/emphasized span (`<i>`, `<em>`, `*...*`, `_..._`).
    RecurringItalic,
    /// Repeated short quoted slang, euphemism, or scare-quoted term.
    RecurringQuoted,
    /// Recurring hyphenated compound or non-dictionary single-word neologism.
    Neologism,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadarHit {
    pub term: String,
    pub kind: RadarKind,
    pub count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint_ru: Option<String>,
    pub category: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_contexts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadarConfig {
    pub min_italic_count: usize,
    pub min_quoted_count: usize,
    pub min_neologism_count: usize,
    pub max_items: usize,
    pub max_examples: usize,
    pub max_italic_words: usize,
    pub max_quoted_words: usize,
    pub min_neologism_chars: usize,
}

impl Default for RadarConfig {
    fn default() -> Self {
        Self {
            min_italic_count: 2,
            min_quoted_count: 2,
            min_neologism_count: 2,
            max_items: 120,
            max_examples: 2,
            max_italic_words: 6,
            max_quoted_words: 4,
            min_neologism_chars: 6,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IdiomAllusionReport {
    pub hits: Vec<RadarHit>,
    pub idiom_count: usize,
    pub italic_count: usize,
    pub quoted_count: usize,
    pub neologism_count: usize,
}

impl IdiomAllusionReport {
    /// Format a compact prompt-ready digest for Book Bible generation or a
    /// single-call pre-draft idiom/wordplay card pass.
    pub fn format_for_bible(&self, max_chars: usize) -> String {
        if self.hits.is_empty() || max_chars == 0 {
            return String::new();
        }
        let mut out = String::from(
            "PRE-FLIGHT IDIOM, ALLUSION & NEOLOGISM RADAR (adapt naturally; keep recurring terms consistent):\n",
        );
        for hit in &self.hits {
            let tag = match hit.kind {
                RadarKind::IdiomAllusion => "IDIOM",
                RadarKind::RecurringItalic => "ITALIC",
                RadarKind::RecurringQuoted => "QUOTED",
                RadarKind::Neologism => "NEOLOGISM",
            };
            let line = match hit.hint_ru.as_deref() {
                Some(hint) => format!(
                    "- [{tag}/{}] \"{}\" (x{}) -> {hint}\n",
                    hit.category, hit.term, hit.count
                ),
                None => format!(
                    "- [{tag}/{}] \"{}\" (x{})\n",
                    hit.category, hit.term, hit.count
                ),
            };
            if out.len() + line.len() > max_chars {
                break;
            }
            out.push_str(&line);
        }
        out.trim_end().to_string()
    }
}

struct IdiomSpec {
    label: &'static str,
    pattern: &'static str,
    category: &'static str,
    hint_ru: &'static str,
}

struct CompiledIdiom {
    spec: &'static IdiomSpec,
    regex: Regex,
}

macro_rules! idiom {
    ($label:expr, $pat:expr, $cat:expr, $hint:expr) => {
        IdiomSpec {
            label: $label,
            pattern: $pat,
            category: $cat,
            hint_ru: $hint,
        }
    };
}

// Universal English idioms, classic literary allusions, loan phrases, and
// common sci-fi/editorial false-friend collocations (zero single-book hacks).
const IDIOM_SPECS: &[IdiomSpec] = &[
    // Literary & cultural allusions
    idiom!(
        "telltale heart",
        r"(?i)\btelltale\s+heart\b",
        "allusion",
        "Аллюзия на По: «сердце-обличитель», не «сердечник»"
    ),
    idiom!(
        "moveable/configurable feast",
        r"(?i)\b(?:moveable|movable|configurable)\s+feast\b",
        "allusion",
        "Отсылка к Хемингуэю («Праздник, который всегда с тобой»): обыграть без буквализма «судно-пиршество»"
    ),
    idiom!(
        "rocket science",
        r"(?i)\brocket\s+science\b",
        "idiom",
        "Идиома «не бином Ньютона / не высшая математика» (если не буквальный каламбур про ракеты)"
    ),
    idiom!(
        "battle royale",
        r"(?i)\bbattle\s+royale\b",
        "idiom",
        "«Ожесточённая/грандиозная схватка», не буквальная «королевская битва»"
    ),
    idiom!(
        "fall from grace",
        r"(?i)\b(?:fall|fell|fallen|falling)?\s*from\s+grace\b",
        "idiom",
        "«Падение с высот / утрата былого положения», не «с грации»"
    ),
    idiom!(
        "ignis fatuus",
        r"(?i)\bignis\s+fatuus\b",
        "allusion",
        "Лат.: «блуждающий огонёк / мираж» (пояснить или перевести)"
    ),
    idiom!(
        "deus ex machina",
        r"(?i)\bdeus\s+ex\s+machina\b",
        "allusion",
        "«Бог из машины» (по смыслу или сохранить в курсиве)"
    ),
    idiom!(
        "achilles' heel",
        r"(?i)\bachilles['’]?\s+heel\b",
        "allusion",
        "«Ахиллесова пята»"
    ),
    idiom!(
        "pandora's box",
        r"(?i)\bpandora['’]?s\s+box\b",
        "allusion",
        "«Ящик Пандоры»"
    ),
    idiom!(
        "trojan horse",
        r"(?i)\btrojan\s+horse\b",
        "allusion",
        "«Троянский конь»"
    ),
    idiom!(
        "sword of damocles",
        r"(?i)\bsword\s+of\s+damocles\b",
        "allusion",
        "«Дамоклов меч»"
    ),
    idiom!(
        "cross the rubicon",
        r"(?i)\bcross(?:ed|ing)?\s+the\s+rubicon\b",
        "allusion",
        "«Перейти Рубикон»"
    ),
    idiom!(
        "pyrrhic victory",
        r"(?i)\bpyrrhic\s+victory\b",
        "allusion",
        "«Пиррова победа»"
    ),
    idiom!(
        "gordian knot",
        r"(?i)\bgordian\s+knot\b",
        "allusion",
        "«Гордиев узел»"
    ),
    idiom!(
        "catch-22",
        r"(?i)\bcatch-22\b",
        "allusion",
        "«Уловка-22» / замкнутый круг"
    ),
    idiom!(
        "pound of flesh",
        r"(?i)\bpound\s+of\s+flesh\b",
        "allusion",
        "Шекспир: «фунт мяса», жестокая плата по долгу"
    ),
    idiom!(
        "white whale",
        r"(?i)\bwhite\s+whale\b",
        "allusion",
        "Отсылка к «Моби Дику»: навязчивая цель"
    ),
    idiom!(
        "albatross",
        r"(?i)\balbatross\s+(?:around|round)\b",
        "allusion",
        "Кольридж: тяжёлое бремя/проклятие"
    ),
    idiom!(
        "brave new world",
        r"(?i)\bbrave\s+new\s+world\b",
        "allusion",
        "Хаксли: «дивный новый мир»"
    ),
    idiom!(
        "big brother",
        r"(?i)\bbig\s+brother\b",
        "allusion",
        "Оруэлл: «Большой Брат»"
    ),
    idiom!(
        "tabula rasa",
        r"(?i)\btabula\s+rasa\b",
        "allusion",
        "Лат.: «чистый лист»"
    ),
    idiom!(
        "coup de grace",
        r"(?i)\bcoup\s+de\s+gr[aâ]ce\b",
        "allusion",
        "Фр.: «удар милосердия / решающий удар»"
    ),
    idiom!(
        "fait accompli",
        r"(?i)\bfait\s+accompli\b",
        "allusion",
        "Фр.: «свершившийся факт»"
    ),
    idiom!(
        "tour de force",
        r"(?i)\btour\s+de\s+force\b",
        "allusion",
        "«Блестящий образец мастерства / триумф»"
    ),
    idiom!(
        "quid pro quo",
        r"(?i)\bquid\s+pro\s+quo\b",
        "allusion",
        "«Услуга за услугу / баш на баш»"
    ),
    idiom!(
        "modus operandi",
        r"(?i)\bmodus\s+operandi\b",
        "allusion",
        "«Почерк / способ действий»"
    ),
    idiom!(
        "non sequitur",
        r"(?i)\bnon\s+sequitur\b",
        "allusion",
        "«Нелогичный вывод / несвязная реплика»"
    ),
    idiom!(
        "procrustean",
        r"(?i)\bprocrustean\s+bed\b",
        "allusion",
        "«Прокрустово ложе»"
    ),
    idiom!(
        "sisyphean",
        r"(?i)\bsisyphean\b",
        "allusion",
        "«Сизифов труд»"
    ),
    // High-frequency English idioms frequently calqued into RU
    idiom!(
        "the house always wins",
        r"(?i)\bthe\s+house\s+(?:that\s+)?(?:always\s+)?w(?:ins|on)\b",
        "idiom",
        "Игорная идиома: «казино/заведение всегда остаётся в выигрыше», не «дом»"
    ),
    idiom!(
        "with extreme prejudice",
        r"(?i)\bwith\s+extreme\s+prejudice\b",
        "idiom",
        "«Без всякой пощады / напрочь», не «с крайним предубеждением»"
    ),
    idiom!(
        "cut corners",
        r"(?i)\bcut(?:s|ting)?\s+(?:all\s+manner\s+of\s+|every\s+|some\s+|a\s+few\s+)?corners?\b",
        "idiom",
        "«Срезать углы / сэкономить на качестве», не «нарезать углы»"
    ),
    idiom!(
        "elbow room",
        r"(?i)\belbow\s+room\b",
        "idiom",
        "«Свободное пространство / простор / место для манёвра», не «места под локтями»"
    ),
    idiom!(
        "cap in hand",
        r"(?i)\bcap\s+in\s+hand\b",
        "idiom",
        "«С повинной / покорно / на поклон», не «с шапкой в руках»"
    ),
    idiom!(
        "skeleton crew",
        r"(?i)\bskeleton\s+crew\b",
        "idiom",
        "«Минимальный / дежурный экипаж», не «скелетный экипаж»"
    ),
    idiom!(
        "playing catch-up",
        r"(?i)\bplay(?:s|ed|ing)?\s+catch[- ]up\b",
        "idiom",
        "«Нагонять / наверстать упущенное»"
    ),
    idiom!(
        "low-hanging fruit",
        r"(?i)\blow[- ]hanging\s+fruit\b",
        "idiom",
        "«Лёгкая добыча / самые простые результаты»"
    ),
    idiom!(
        "marching orders",
        r"(?i)\bmarching\s+orders\b",
        "idiom",
        "«Увольнение / отставка / указать на дверь» (в военном контексте — приказ выступить)"
    ),
    idiom!(
        "earn your keep",
        r"(?i)\bearn(?:s|ed|ing)?\s+(?:my|your|his|her|their|our)\s+keep\b",
        "idiom",
        "«Отрабатывать свой хлеб / оправдывать содержание»"
    ),
    idiom!(
        "at each other's throats",
        r"(?i)\bat\s+each\s+other['’]?s\s+throats\b",
        "idiom",
        "«Грызться / готовы перегрызть друг другу глотки»"
    ),
    idiom!(
        "apron strings",
        r"(?i)\bapron\s+strings\b",
        "idiom",
        "«Держаться за юбку / не отпускать от себя»"
    ),
    idiom!(
        "draw a blank",
        r"(?i)\bdraw(?:s|n|ing)?\s+a\s+blank\b|\bdrew\s+a\s+blank\b",
        "idiom",
        "«Вернуться с пустыми руками / не найти ничего»"
    ),
    idiom!(
        "no ears for",
        r"(?i)\bno\s+ears\s+for\b",
        "idiom",
        "«Не до него / пропускать мимо ушей», не «не было ушей»"
    ),
    idiom!(
        "blow own trumpet",
        r"(?i)\bblow\s+(?:my|your|his|her|their|our)\s+own\s+(?:trumpet|horn)\b",
        "idiom",
        "«Хвастаться / расхваливать себя»"
    ),
    idiom!(
        "old hand",
        r"(?i)\ban?\s+old\s+hand\b",
        "idiom",
        "«Тёртый калач / опытный человек»"
    ),
    idiom!(
        "for a pastime",
        r"(?i)\bfor\s+a\s+pastime\b",
        "idiom",
        "«Постоянно / как по расписанию / с завидной регулярностью»"
    ),
    idiom!(
        "better handle on",
        r"(?i)\bbetter\s+handle\s+on\b",
        "idiom",
        "«Лучше разбираться / яснее понимать», не «более твёрдая рука»"
    ),
    idiom!(
        "bloody-handed",
        r"(?i)\bbloody[- ]handed\b",
        "idiom",
        "«Кровавый / запятнанный кровью», не «с окровавленными руками» (если неодушевлённое)"
    ),
    idiom!(
        "in the middle of nowhere",
        r"(?i)\bin\s+the\s+middle\s+of\s+nowhere\b",
        "idiom",
        "«В глуши / чёрт-те где», не «посреди нигде»"
    ),
    idiom!(
        "on the same page",
        r"(?i)\bon\s+the\s+same\s+page\b",
        "idiom",
        "«Заодно / на одной волне», не «на одной странице»"
    ),
    idiom!(
        "make a difference",
        r"(?i)\b(?:mak(?:e|es|ing)|made)\s+a\s+difference\b",
        "idiom",
        "«Иметь значение / менять дело», не «делать разницу»"
    ),
    idiom!(
        "end of the day",
        r"(?i)\bat\s+the\s+end\s+of\s+the\s+day\b",
        "idiom",
        "«В конечном счёте / в итоге», не «в конце дня»"
    ),
    idiom!(
        "bite the bullet",
        r"(?i)\bbit(?:e|es|ing|ten)?\s+the\s+bullet\b|\bbit\s+the\s+bullet\b",
        "idiom",
        "«Стиснуть зубы / решиться на неприятное»"
    ),
    idiom!(
        "silver lining",
        r"(?i)\bsilver\s+lining\b",
        "idiom",
        "«Светлая сторона / луч надежды / нет худа без добра»"
    ),
    idiom!(
        "elephant in the room",
        r"(?i)\belephant\s+in\s+the\s+room\b",
        "idiom",
        "«Слон в комнате / очевидная замалчиваемая проблема»"
    ),
    idiom!(
        "red herring",
        r"(?i)\bred\s+herring\b",
        "idiom",
        "«Отвлекающий манёвр / ложный след»"
    ),
    idiom!(
        "wild goose chase",
        r"(?i)\bwild[- ]goose\s+chase\b",
        "idiom",
        "«Пустая погоня / напрасные поиски»"
    ),
    idiom!(
        "tip of the iceberg",
        r"(?i)\btip\s+of\s+the\s+iceberg\b",
        "idiom",
        "«Верхушка айсберга»"
    ),
    idiom!(
        "canary in a coal mine",
        r"(?i)\bcanary\s+in\s+(?:a|the)\s+coal\s*mine\b",
        "idiom",
        "«Тревожный звоночек / предвестник беды»"
    ),
    idiom!(
        "point of no return",
        r"(?i)\bpoint\s+of\s+no\s+return\b",
        "idiom",
        "«Точка невозврата»"
    ),
    idiom!(
        "double-edged sword",
        r"(?i)\bdouble[- ]edged\s+sword\b",
        "idiom",
        "«Палка о двух концах»"
    ),
    idiom!(
        "slippery slope",
        r"(?i)\bslippery\s+slope\b",
        "idiom",
        "«Скользкая дорожка»"
    ),
    idiom!(
        "burn the candle",
        r"(?i)\bburn(?:s|ed|ing)?\s+the\s+candle\s+at\s+both\s+ends\b",
        "idiom",
        "«Работать на износ / сжигать себя»"
    ),
    idiom!(
        "read between the lines",
        r"(?i)\bread(?:s|ing)?\s+between\s+the\s+lines\b",
        "idiom",
        "«Читать между строк»"
    ),
    idiom!(
        "barking up the wrong tree",
        r"(?i)\bbark(?:s|ed|ing)?\s+up\s+the\s+wrong\s+tree\b",
        "idiom",
        "«Копать не туда / ошибиться адресом»"
    ),
    idiom!(
        "break the ice",
        r"(?i)\bbreak(?:s|ing)?\s+the\s+ice|\bbroke\s+the\s+ice\b",
        "idiom",
        "«Разрядить обстановку / растопить лёд»"
    ),
    idiom!(
        "cold feet",
        r"(?i)\bcold\s+feet\b",
        "idiom",
        "«Сдрейфить / пойти на попятную»"
    ),
    idiom!(
        "cut to the chase",
        r"(?i)\bcut(?:s|ting)?\s+to\s+the\s+chase\b",
        "idiom",
        "«Перейти сразу к делу»"
    ),
    idiom!(
        "devil's advocate",
        r"(?i)\bdevil['’]?s\s+advocate\b",
        "idiom",
        "«Адвокат дьявола»"
    ),
    idiom!(
        "dutch courage",
        r"(?i)\bdutch\s+courage\b",
        "idiom",
        "«Храбрость для куража / пьяная смелость»"
    ),
    idiom!(
        "fair game",
        r"(?i)\bfair\s+game\b",
        "idiom",
        "«Законная добыча / можно не стесняться»"
    ),
    idiom!(
        "fall on deaf ears",
        r"(?i)\bf(?:all|ell|allen|alling)(?:s)?\s+on\s+deaf\s+ears\b",
        "idiom",
        "«Остаться без ответа / впустую»"
    ),
    idiom!(
        "fly on the wall",
        r"(?i)\bfly\s+on\s+the\s+wall\b",
        "idiom",
        "«Незаметный свидетель»"
    ),
    idiom!(
        "get out of hand",
        r"(?i)\bg(?:et|ets|ot|etting)\s+out\s+of\s+hand\b",
        "idiom",
        "«Выйти из-под контроля»"
    ),
    idiom!(
        "hit the nail on the head",
        r"(?i)\bhit(?:s|ting)?\s+the\s+nail\s+on\s+the\s+head\b",
        "idiom",
        "«Попасть в самую точку»"
    ),
    idiom!(
        "in hot water",
        r"(?i)\bin\s+hot\s+water\b",
        "idiom",
        "«В переплёте / в неприятностях»"
    ),
    idiom!(
        "jump the gun",
        r"(?i)\bjump(?:s|ed|ing)?\s+the\s+gun\b",
        "idiom",
        "«Поторопиться / фальстарт»"
    ),
    idiom!(
        "kill two birds",
        r"(?i)\bkill(?:s|ed|ing)?\s+two\s+birds\b",
        "idiom",
        "«Убить двух зайцев»"
    ),
    idiom!(
        "let the cat out",
        r"(?i)\blet(?:s|ting)?\s+the\s+cat\s+out\s+of\s+the\s+bag\b",
        "idiom",
        "«Проболтаться / выдать секрет»"
    ),
    idiom!(
        "miss the boat",
        r"(?i)\bmiss(?:es|ed|ing)?\s+the\s+boat\b",
        "idiom",
        "«Упустить момент / опоздать»"
    ),
    idiom!(
        "no love lost",
        r"(?i)\bno\s+love\s+lost\b",
        "idiom",
        "«Не питать тёплых чувств / недолюбливать»"
    ),
    idiom!(
        "once in a blue moon",
        r"(?i)\bonce\s+in\s+a\s+blue\s+moon\b",
        "idiom",
        "«Раз в сто лет / крайне редко»"
    ),
    idiom!(
        "piece of cake",
        r"(?i)\bpiece\s+of\s+cake\b",
        "idiom",
        "«Проще простого / пара пустяков»"
    ),
    idiom!(
        "pulling someone's leg",
        r"(?i)\bpull(?:s|ed|ing)?\s+(?:my|your|his|her|their|our)\s+leg\b",
        "idiom",
        "«Разыгрывать / подкалывать»"
    ),
    idiom!(
        "rule of thumb",
        r"(?i)\brule\s+of\s+thumb\b",
        "idiom",
        "«Практическое / эмпирическое правило»"
    ),
    idiom!(
        "saving grace",
        r"(?i)\bsaving\s+grace\b",
        "idiom",
        "«Единственное достоинство / спасительная черта»"
    ),
    idiom!(
        "spill the beans",
        r"(?i)\bspill(?:s|ed|ing)?\s+the\s+beans\b",
        "idiom",
        "«Проболтаться / выложить всё»"
    ),
    idiom!(
        "pinch of salt",
        r"(?i)\b(?:pinch|grain)\s+of\s+salt\b",
        "idiom",
        "«С долей скепсиса / критически»"
    ),
    idiom!(
        "through thick and thin",
        r"(?i)\bthrough\s+thick\s+and\s+thin\b",
        "idiom",
        "«И в горе, и в радости / несмотря ни на что»"
    ),
    idiom!(
        "under the weather",
        r"(?i)\bunder\s+the\s+weather\b",
        "idiom",
        "«Нездоровится / не в форме»"
    ),
    idiom!(
        "white elephant",
        r"(?i)\bwhite\s+elephant\b",
        "idiom",
        "«Чемодан без ручки / разорительный подарок»"
    ),
    idiom!(
        "wolf in sheep's clothing",
        r"(?i)\bwolf\s+in\s+sheep['’]?s\s+clothing\b",
        "idiom",
        "«Волк в овечьей шкуре»"
    ),
    idiom!(
        "zero-sum game",
        r"(?i)\bzero[- ]sum\s+game\b",
        "idiom",
        "«Игра с нулевой суммой»"
    ),
    idiom!(
        "stick to guns",
        r"(?i)\bstick(?:s|ing)?\s+to\s+(?:my|your|his|her|their|our)\s+guns\b|\bstuck\s+to\s+(?:my|your|his|her|their|our)\s+guns\b",
        "idiom",
        "«Стоять на своём / не отступать»"
    ),
    idiom!(
        "short end of the stick",
        r"(?i)\bshort\s+end\s+of\s+the\s+stick\b",
        "idiom",
        "«Оказаться в проигрыше / досталось худшее»"
    ),
    idiom!(
        "bury the hatchet",
        r"(?i)\bbur(?:y|ies|ied|ying)\s+the\s+hatchet\b",
        "idiom",
        "«Зарыть топор войны / помириться»"
    ),
    idiom!(
        "in the same boat",
        r"(?i)\bin\s+the\s+same\s+boat\b",
        "idiom",
        "«В одной лодке / в одном положении»"
    ),
    idiom!(
        "rock the boat",
        r"(?i)\brock(?:s|ed|ing)?\s+the\s+boat\b",
        "idiom",
        "«Раскачивать лодку»"
    ),
    idiom!(
        "go the extra mile",
        r"(?i)\b(?:g(?:o|oes|one|oing)|went)\s+the\s+extra\s+mile\b",
        "idiom",
        "«Сделать сверх меры / приложить лишние усилия»"
    ),
    idiom!(
        "up the ante",
        r"(?i)\bup(?:s|ped|ping)?\s+the\s+ante\b",
        "idiom",
        "«Поднять ставки»"
    ),
    idiom!(
        "raise the bar",
        r"(?i)\brais(?:e|es|ed|ing)\s+the\s+bar\b",
        "idiom",
        "«Поднять планку»"
    ),
    idiom!(
        "move the goalposts",
        r"(?i)\bmov(?:e|es|ed|ing)\s+the\s+goalposts\b",
        "idiom",
        "«Менять правила на ходу»"
    ),
    idiom!(
        "take a toll",
        r"(?i)\bt(?:ake|akes|ook|aken|aking)\s+(?:a|its|their)\s+toll\b",
        "idiom",
        "«Давать о себе знать / тяжело сказываться»"
    ),
    idiom!(
        "batten down the hatches",
        r"(?i)\bbatten(?:s|ed|ing)?\s+down\s+the\s+hatches\b",
        "idiom",
        "«Задраить люки / приготовиться к буре»"
    ),
    idiom!(
        "dead in the water",
        r"(?i)\bdead\s+in\s+the\s+water\b",
        "idiom",
        "«Намертво встать / безнадёжно заглохнуть»"
    ),
    idiom!(
        "high and dry",
        r"(?i)\bhigh\s+and\s+dry\b",
        "idiom",
        "«На мели / без помощи»"
    ),
    idiom!(
        "out of the woods",
        r"(?i)\bout\s+of\s+the\s+woods\b",
        "idiom",
        "«Вне опасности / худшее позади»"
    ),
    idiom!(
        "on thin ice",
        r"(?i)\bon\s+thin\s+ice\b",
        "idiom",
        "«По тонкому льду»"
    ),
    idiom!(
        "walk on eggshells",
        r"(?i)\bwalk(?:s|ed|ing)?\s+on\s+eggshells\b",
        "idiom",
        "«Ходить на цыпочках / осторожничать»"
    ),
    idiom!(
        "smoke and mirrors",
        r"(?i)\bsmoke\s+and\s+mirrors\b",
        "idiom",
        "«Пыль в глаза / фокус-покус»"
    ),
    idiom!(
        "throw under the bus",
        r"(?i)\bthr(?:ow|ows|ew|own|owing)\s+\w+\s+under\s+the\s+bus\b",
        "idiom",
        "«Подставить / сделать козлом отпущения»"
    ),
    idiom!(
        "bite off more",
        r"(?i)\bbit(?:e|es|ing)?\s+off\s+more\s+than\b",
        "idiom",
        "«Взвалить на себя непосильное»"
    ),
    idiom!(
        "devil in the details",
        r"(?i)\bdevil\s+is\s+in\s+the\s+details\b",
        "idiom",
        "«Дьявол кроется в деталях»"
    ),
    idiom!(
        "shoot the messenger",
        r"(?i)\bshoot(?:s|ing)?\s+the\s+messenger\b",
        "idiom",
        "«Казнить гонца»"
    ),
    idiom!(
        "throw in the towel",
        r"(?i)\bthr(?:ow|ows|ew|own|owing)\s+in\s+the\s+towel\b",
        "idiom",
        "«Выбросить полотенце / сдаться»"
    ),
    idiom!(
        "call it a day",
        r"(?i)\bcall(?:s|ed|ing)?\s+it\s+a\s+day\b",
        "idiom",
        "«Закруглиться / хватит на сегодня»"
    ),
    idiom!(
        "a step too far",
        r"(?i)\ba\s+step\s+too\s+far\b",
        "idiom",
        "«Перебор / зайти слишком далеко», не «шаг слишком далеко»"
    ),
    idiom!(
        "where there's a will",
        r"(?i)\bwhere\s+there['’]?s\s+a\s+will\b",
        "idiom",
        "«Было бы желание — найдётся и способ»"
    ),
    idiom!(
        "you can't make an omelette",
        r"(?i)\bomelettes?,?\s+eggs\b|\bmake\s+an\s+omelette\b",
        "idiom",
        "«Лес рубят — щепки летят / без битых яиц омлет не выйдет»"
    ),
    idiom!(
        "chew on the scenery",
        r"(?i)\bchew(?:s|ed|ing)?\s+(?:on\s+)?the\s+scenery\b",
        "idiom",
        "«Переигрывать» (либо по контексту «разнести всё вокруг»), не «жевать пейзаж»"
    ),
    idiom!(
        "on the nose",
        r"(?i)\bon\s+the\s+nose\b",
        "idiom",
        "«Точно в цель / в лоб / буквально»"
    ),
    idiom!(
        "in the dark",
        r"(?i)\bin\s+the\s+dark\b",
        "idiom",
        "«В неведении» (или буквальная темнота — проверить контекст)"
    ),
    idiom!(
        "a lot on my plate",
        r"(?i)\bon\s+(?:my|your|his|her|their|our)\s+plate\b",
        "idiom",
        "«Полон рот забот / дел невпроворот»"
    ),
    idiom!(
        "take it for granted",
        r"(?i)\btak(?:e|es|ing|en)\s+(?:it\s+)?for\s+granted\b|\btook\s+(?:it\s+)?for\s+granted\b",
        "idiom",
        "«Принимать как должное»"
    ),
    idiom!(
        "long shot",
        r"(?i)\ba\s+long\s+shot\b",
        "idiom",
        "«Авантюра / слабый шанс»"
    ),
    idiom!(
        "silver bullet",
        r"(?i)\bsilver\s+bullet\b",
        "idiom",
        "«Панацея / волшебное средство»"
    ),
    idiom!(
        "smoking gun",
        r"(?i)\bsmoking\s+gun\b",
        "idiom",
        "«Железная улика»"
    ),
    idiom!(
        "glass ceiling",
        r"(?i)\bglass\s+ceiling\b",
        "idiom",
        "«Стеклянный потолок»"
    ),
    idiom!(
        "red tape",
        r"(?i)\bred\s+tape\b",
        "idiom",
        "«Бюрократическая волокита»"
    ),
    idiom!(
        "green light",
        r"(?i)\bgreen\s+light\b",
        "idiom",
        "«Зелёный свет / добро»"
    ),
    idiom!(
        "wake-up call",
        r"(?i)\bwake[- ]up\s+call\b",
        "idiom",
        "«Тревожный сигнал / повод очнуться»"
    ),
    idiom!(
        "gut feeling",
        r"(?i)\bgut\s+feeling\b",
        "idiom",
        "«Чутьё / нутром чую»"
    ),
    idiom!(
        "brass tacks",
        r"(?i)\bbrass\s+tacks\b",
        "idiom",
        "«К сути дела»"
    ),
    idiom!(
        "cold shoulder",
        r"(?i)\bcold\s+shoulder\b",
        "idiom",
        "«Холодный приём / игнорировать»"
    ),
    idiom!(
        "second thoughts",
        r"(?i)\bsecond\s+thoughts\b",
        "idiom",
        "«Сомнения / передумать»"
    ),
    idiom!(
        "split hairs",
        r"(?i)\bsplit(?:s|ting)?\s+hairs\b",
        "idiom",
        "«Придираться к мелочам»"
    ),
    idiom!(
        "time flies",
        r"(?i)\btime\s+flies\b",
        "idiom",
        "«Время летит»"
    ),
    // Sci-fi & UK/US false-friend collocations
    idiom!(
        "aerial data/survey",
        r"(?i)\baerial\s+(?:data|survey|view|behemoth|platform|drone)\b",
        "false_friend",
        "«Воздушный / с воздуха» (аэросъёмка), НЕ «с антенн»!"
    ),
    idiom!(
        "missile weapon",
        r"(?i)\bmissile\s+weapons?\b",
        "false_friend",
        "«Метательное оружие», не обязательно «ракетное»"
    ),
    idiom!(
        "luxury/habitat tank",
        r"(?i)\b(?:luxury|habitat|habitation)\s+tanks?\b",
        "false_friend",
        "«Жилой бак / капсула / резервуар», НЕ боевой «танк»!"
    ),
    idiom!(
        "sample tank",
        r"(?i)\bsample\s+tanks?\b",
        "false_friend",
        "«Бак/контейнер для образцов», НЕ «образцовый бак»!"
    ),
    idiom!(
        "recovery unit",
        r"(?i)\brecovery\s+units?\b",
        "false_friend",
        "«Эвакуационный / поисковый аппарат (дрон)», проверь одушевлённость!"
    ),
    idiom!(
        "clean-up process",
        r"(?i)\bclean[- ]?up\s+(?:process|pass|routine)\b",
        "false_friend",
        "«Очистка / фильтрация данных», НЕ военная «зачистка»"
    ),
    idiom!(
        "favourite band",
        r"(?i)\b(?:radio|frequency|favourite|favorite|narrow|broad)\s+band\b",
        "false_friend",
        "«Диапазон / полоса частот», НЕ «музыкальная группа»"
    ),
    idiom!(
        "reactive chemistry",
        r"(?i)\breactive\s+(?:hydrogen|oxygen|gas|compound|chemistry|element)\b",
        "false_friend",
        "«Реакционноспособный / химически активный», НЕ «реактивный (самолётный)»"
    ),
    idiom!(
        "background concatenation",
        r"(?i)\bconcatenation\b",
        "false_friend",
        "«Нагромождение / сплетение / цепь» (редко букв. «сцепление»)"
    ),
    idiom!(
        "drawing a breath",
        r"(?i)\bdraw(?:s|ing|n)?\s+(?:a\s+)?(?:\w+\s+)?breath\b|\bdrew\s+(?:a\s+)?(?:\w+\s+)?breath\b",
        "false_friend",
        "«Вдохнуть / перевести дух», НЕ «выдохнуть»!"
    ),
    idiom!(
        "living-ness",
        r"(?i)\bliving[- ]ness\b",
        "neologism",
        "Авторский субстантиватив: «живость / сама живая природа», не оставлять суффикс `-ness`"
    ),
    idiom!(
        "keep from (doing)",
        r"(?i)\bkeep(?:s|ing)?\s+(?:from|it\s+from)\b",
        "false_friend",
        "Проверить полярность: «удержать от» vs «сохранить благодаря»"
    ),
    idiom!(
        "advance reader",
        r"(?i)\badvance\s+reader\b",
        "false_friend",
        "Издательск.: «бета-ридер / первый читатель рукописи», не «первопроходец»"
    ),
    idiom!(
        "imprint (publishing)",
        r"(?i)\ban\s+imprint\s+of\b",
        "false_friend",
        "Издательск.: «импринт», не «отпечаток»"
    ),
    // Expanded curated corpus (6-file audited & deduplicated merge)
    // --- allusion ---
    idiom!(
        "a Cassandra",
        r"(?i)\b(?:a\s+Cassandra|Cassandra\s+(?:complex|warnings?|prophec(?:y|ies)))\b",
        "allusion",
        "Кассандра: пророчит беду, но ей не верят. Не имя случайной женщины."
    ),
    idiom!(
        "a gramme is better than a damn",
        r"(?i)\ba\s+gram(?:me)?\s+is\s+better\s+than\s+a\s+damn\b",
        "allusion",
        "У Хаксли рифмованная реклама сомы. Можно «Лучше грамм, чем шум и гам». Не теряйте рифму ради буквального damn."
    ),
    idiom!(
        "a modest proposal",
        r"(?i)\bmodest\s+proposal\b",
        "allusion",
        "Свифт: людоедская сатира под видом благого предложения. Ирония обязательна, не нейтральное «скромное предложение»."
    ),
    idiom!(
        "a Scrooge",
        r"(?i)\b(?:a|an\s+old|such\s+a|old)\s+Scrooge\b",
        "allusion",
        "Диккенс: скряга, сквалыга. «Скрудж» понятен, но иногда лучше «жмот»."
    ),
    idiom!(
        "a thorn in the flesh",
        r"(?i)\b(?:a\s+)?thorn\s+in\s+(?:the|my|your|his|her|our|their|one['’]s)\s+(?:flesh|side)\b",
        "allusion",
        "Апостол Павел. «Жало в плоть», в быту «вечная заноза». Не принимайте за настоящее ранение."
    ),
    idiom!(
        "abandon all hope",
        r"(?i)\babandon\s+all\s+hope\b",
        "allusion",
        "«оставь надежду всяк сюда входящий» (Данте, «Ад»); не «бросьте всю надежду»."
    ),
    idiom!(
        "all that glitters is not gold",
        r"(?i)\b(?:all\s+that\s+glitters\s+is\s+not\s+gold|not\s+all\s+that\s+glitters\s+is\s+gold)\b",
        "allusion",
        "«не всё то золото, что блестит» (Шекспир); не «всё блестящее — не золото»."
    ),
    idiom!(
        "all the world's a stage",
        r"(?i)\b(?:all\s+the\s+world['’]s\s+a\s+stage|the\s+world\s+is\s+a\s+stage)\b",
        "allusion",
        "«весь мир — театр» (Шекспир, «Как вам это понравится»); не «весь мир — сцена»."
    ),
    idiom!(
        "Ariadne's thread",
        r"(?i)\b(?:ariadne['’]s\s+thread|thread\s+of\s+ariadne)\b",
        "allusion",
        "Из мифа о Тесее — «нить Ариадны», «путеводная нить». Не «тема Ариадны», если речь о выходе из тупика."
    ),
    idiom!(
        "artful dodger",
        r"(?i)\bartful\s+dodger\b",
        "allusion",
        "Диккенс: Ловкий Плут, юный карманник. «Ловкий Плут», «проныра». Не «искусный уклонист»."
    ),
    idiom!(
        "Augean stables",
        r"(?i)\baugean\s+stables?\b",
        "allusion",
        "Греч. миф: «авгиевы конюшни» — запущенная грязь или бардак. Не «стойла Авгия»."
    ),
    idiom!(
        "Bah, humbug",
        r"(?i)\bbah,?\s+humbug\b",
        "allusion",
        "Диккенс (Скрудж): «Вздор! / Чепуха! / Тьфу, чушь собачья!» — ворчливое презрение к празднику."
    ),
    idiom!(
        "bartleby / prefer not to",
        r"(?i)\b(?:bartleby|i\s+(?:would|should)\s+prefer\s+not\s+to)\b",
        "allusion",
        "Мелвилл: вежливый пассивный отказ. «Я бы предпочёл воздержаться». Не «предпочитаю не»."
    ),
    idiom!(
        "best-laid plans",
        r"(?i)\b(?:the\s+)?best[- ]laid\s+(?:plans|schemes)\b",
        "allusion",
        "«лучшие планы» (Бёрнс: лучшие планы мышей и людей); «планы прахом»."
    ),
    idiom!(
        "better angels of our nature",
        r"(?i)\bbetter\s+angels\s+of\s+(?:our\s+)?nature\b",
        "allusion",
        "«лучшие ангелы нашей натуры» (Линкольн); «благородные порывы»."
    ),
    idiom!(
        "brief candle",
        r"(?i)\bbrief\s+candle\b",
        "allusion",
        "«короткая свеча» (Макбет: жизнь — быстротечный огонёк); лучше «жизнь — миг»."
    ),
    idiom!(
        "Call me Ishmael",
        r"(?i)\bCall\s+me\s+Ishmael\b",
        "allusion",
        "Зачин «Моби Дика». «Зовите меня Измаил». Не «Позвоните мне, Ишмаэль»."
    ),
    idiom!(
        "cassandra",
        r"(?i)\bcassandra(?:['’]s)?\b",
        "allusion",
        "Кассандра: предсказывает беду, но ей не верят. Дать «вещая Кассандра». Не просто имя."
    ),
    idiom!(
        "Cassandra's curse",
        r"(?i)\b(?:cassandra['’]s\s+curse|curse\s+of\s+cassandra)\b",
        "allusion",
        "Кассандра предвидит беду, но ей не верят. «Проклятие Кассандры», не «проклятие от Кассандры»."
    ),
    idiom!(
        "Cassandra's warnings",
        r"(?i)\b(?:cassandra['’]s\s+(?:warnings?|prophec(?:y|ies))|cassandra\s+complex|modern(?:[-‐‑]|\s+)day\s+cassandra)\b",
        "allusion",
        "Кассандра предвидела беду, ей не верили. «Пророчества Кассандры», «неуслышанные предостережения», не пустые страхи."
    ),
    idiom!(
        "cast the first stone",
        r"(?i)\bcast(?:s|ing)?\s+the\s+first\s+stone\b",
        "allusion",
        "«Пусть первым бросит камень тот, кто без греха». «Первым осудить», не «кинуть первый булыжник»."
    ),
    idiom!(
        "centre cannot hold",
        r"(?i)\b(?:the\s+)?cent(?:er|re)\s+cannot\s+hold\b",
        "allusion",
        "«центр не держит / мир распадается» (Йейтс, «Второе пришествие»); не «центр не может держать»."
    ),
    idiom!(
        "Cheshire cat",
        r"(?i)\bcheshire\s+cat\b",
        "allusion",
        "Кэрролл («Алиса»): «Чеширский кот» (grin like ~ ухмыляться во весь рот). Не «кот из Чешира»."
    ),
    idiom!(
        "Cheshire grin",
        r"(?i)\bCheshire\s+(?:cat|grin|smile)\b",
        "allusion",
        "Чеширский Кот: широкая загадочная улыбка до ушей. «Чеширская», не «чеширский сыр»."
    ),
    idiom!(
        "colossal wreck",
        r"(?i)\bcolossal\s+wreck\b",
        "allusion",
        "«исполинские руины» (Шелли, «Озимандия»); не «колоссальная авария»."
    ),
    idiom!(
        "curiouser and curiouser",
        r"(?i)\bcuriouser\s+and\s+curiouser\b",
        "allusion",
        "Алиса нарушает грамматику от изумления. «Всё чудесатее и чудесатее». Не выправляйте всю детскую речь до нормы."
    ),
    idiom!(
        "dagger of the mind",
        r"(?i)\bdagger\s+of\s+the\s+mind\b",
        "allusion",
        "«кинжал воображения» (Макбет); не «кинжал разума»."
    ),
    idiom!(
        "Damascus moment",
        r"(?i)\b(?:road\s+to\s+Damascus|Damascus(?:\s+road)?\s+(?:moment|conversion|experience))\b",
        "allusion",
        "Обращение Савла: внезапное прозрение, перелом. «Путь в Дамаск» без намёка читатель может не понять."
    ),
    idiom!(
        "dark and stormy night",
        r"(?i)\bdark\s+and\s+stormy\s+night\b",
        "allusion",
        "«тёмная и бурная ночь» (Бульвер-Литтон); штамп «в ночь, полную ненастья»."
    ),
    idiom!(
        "darkness visible",
        r"(?i)\bdarkness\s+visible\b",
        "allusion",
        "«видимая тьма / тьма, которую видно» (Мильтон, «Потерянный рай»); не «тёмная видимость»."
    ),
    idiom!(
        "Dickensian squalor",
        r"(?i)\bDickensian\s+(?:conditions|squalor|poverty|workhouse|slum|gloom|orphanage)\b",
        "allusion",
        "«Диккенсовская» нищета и мрак, как из трущоб XIX века. Не комплимент стилю."
    ),
    idiom!(
        "discretion is the better part of valour",
        r"(?i)\b(?:discretion\s+is\s+the\s+better\s+part\s+of\s+valou?r|the\s+better\s+part\s+of\s+valou?r)\b",
        "allusion",
        "«осторожность — лучшая часть доблести» (Генрих IV); живее «бережёного Бог бережёт»."
    ),
    idiom!(
        "dog that didn't bark",
        r"(?i)\bdog\s+that\s+(?:didn['’]t|did\s+not)\s+bark\b",
        "allusion",
        "Конан Дойл («Серебряный»): «собака, которая не залаяла» — красноречивое отсутствие ожидаемого события."
    ),
    idiom!(
        "dogs of war",
        r"(?i)\b(?:the\s+)?dogs\s+of\s+war\b",
        "allusion",
        "«псы войны» (Юлий Цезарь); так и устоялось, не «собаки войны»."
    ),
    idiom!(
        "doublethink",
        r"(?i)\bdouble(?:[-‐‑]|\s+)?think\b",
        "allusion",
        "Оруэлловское «двоемыслие» — вера в два взаимоисключающих суждения. Не «двойное обдумывание»."
    ),
    idiom!(
        "doubting Thomas",
        r"(?i)\bdoubting\s+thomas(?:es)?\b",
        "allusion",
        "Евангелие (Ин. 20): «Фома неверующий». Не «сомневающийся Томас»."
    ),
    idiom!(
        "down the rabbit hole",
        r"(?i)\bdown\s+the\s+rabbit\s+hole\b",
        "allusion",
        "Кэрролл («Алиса»): «в кроличью нору» — погрузиться в странный/запутанный мир или расследование. Не «вниз по яме кролика»."
    ),
    idiom!(
        "east of Eden",
        r"(?i)\beast\s+of\s+eden\b",
        "allusion",
        "«к востоку от рая / Эдема» (Стейнбек, Бытие); не «восток Эдема»."
    ),
    idiom!(
        "eldritch / lovecraftian",
        r"(?i)\b(?:lovecraftian|eldritch|cyclopean|nameless\s+horror)\b",
        "allusion",
        "Лавкрафт: непостижимый, чуждый ужас. «Непостижимый», «богомерзкий». Не «эльфийский»."
    ),
    idiom!(
        "et tu",
        r"(?i)\bet\s+tu,?\s+(?:Brute|[a-z]+)\b",
        "allusion",
        "«И ты, Брут?» — упрёк предавшему другу. Оставляйте узнаваемую формулу."
    ),
    idiom!(
        "Et tu, Brute",
        r"(?i)\bet\s+tu,?\s+brute\b",
        "allusion",
        "Шекспир («Юлий Цезарь»): «И ты, Брут!» — горький упрёк предателю. Переводить канонической фразой."
    ),
    idiom!(
        "evil that men do",
        r"(?i)\bevil\s+that\s+men\s+do\b",
        "allusion",
        "«зло, которое творят люди» (Юлий Цезарь); не «мужчины»."
    ),
    idiom!(
        "eye of a needle",
        r"(?i)\bthrough\s+(?:the|an)\s+eye\s+of\s+a\s+needle\b",
        "allusion",
        "Евангелие: «верблюд сквозь игольные уши» — почти невозможное. Именно «уши», не «глаз»."
    ),
    idiom!(
        "Faustian bargain",
        r"(?i)\bFaustian\s+(?:bargain|pact|deal)\b",
        "allusion",
        "Сделка с дьяволом, продать душу за знание или власть."
    ),
    idiom!(
        "feet of clay",
        r"(?i)\bfeet\s+of\s+clay\b",
        "allusion",
        "Библия (Дан. 2): «на глиняных ногах» — скрытая слабость великана/кумира. Не «ступни из глины»."
    ),
    idiom!(
        "fly too close to the sun",
        r"(?i)\b(?:fly|flies|flew|flown|flying)\s+too\s+close\s+to\s+the\s+sun\b",
        "allusion",
        "Миф об Икаре: «подлететь слишком близко к солнцу / обжечь крылья от гордыни». Удерживайте мифологический оттенок."
    ),
    idiom!(
        "for whom the bell tolls",
        r"(?i)\bfor\s+whom\s+the\s+bell\s+tolls\b",
        "allusion",
        "Донн: «По ком звонит колокол» — смерть каждого касается всех. Не «для кого звонит звонок»."
    ),
    idiom!(
        "four score and seven",
        r"(?i)\bfour\s+score\s+and\s+seven\b",
        "allusion",
        "«четырежды двадцать и семь» = 87 лет (Линкольн, Геттисберг); не «четыре двадцать семь»."
    ),
    idiom!(
        "gird your loins",
        r"(?i)\bgird(?:ed|s|ing)?\s+(?:up\s+)?(?:your|his|their|my|our)\s+loins\b",
        "allusion",
        "Библейское «приготовиться к делу»: «засучить рукава». Не «опоясать чресла» в бытовой сцене."
    ),
    idiom!(
        "good Samaritan",
        r"(?i)\bgood\s+samaritans?\b",
        "allusion",
        "Притча о милосердном самарянине. О случайном помощнике — «добрый самаритянин», не «хороший самаритянин»."
    ),
    idiom!(
        "grapes of wrath",
        r"(?i)\bgrapes\s+of\s+wrath\b",
        "allusion",
        "«гроздья гнева» (Стейнбек; Откровение); не «виноград ярости»."
    ),
    idiom!(
        "Great Old Ones",
        r"(?i)\bgreat\s+old\s+ones\b",
        "allusion",
        "У Лавкрафта «Великие Древние». Не «великие старики». Сверьте, как в цикле названы Elder Gods и Elder Things."
    ),
    idiom!(
        "greeks bearing gifts",
        r"(?i)\b(?:greeks\s+bearing\s+gifts|beware\s+of\s+greeks)\b",
        "allusion",
        "Троя: «бойтесь данайцев, дары приносящих». Не «греки с подарками»."
    ),
    idiom!(
        "green-eyed monster",
        r"(?i)\bgreen[-\s]+eyed\s+monster\b",
        "allusion",
        "Шекспир («Отелло»): «чудовище с зелёными глазами» — ревность/зависть. Не буквально «зеленоглазый монстр»."
    ),
    idiom!(
        "hoist with own petard",
        r"(?i)\bhoist(?:ed)?\s+(?:with|by)\s+(?:one['’]s|his|her|their|my|your|our)\s+own\s+petard\b",
        "allusion",
        "Шекспир («Гамлет»): «попасть в собственную ловушку / подорваться на своей мине». Не «поднят собственной петардой»."
    ),
    idiom!(
        "house divided against itself",
        r"(?i)\bhouse\s+divided\s+against\s+itself\b",
        "allusion",
        "«дом, разделившийся сам в себе» (Линкольн/Евангелие); «расколотое общество»."
    ),
    idiom!(
        "Icarus flight",
        r"(?i)\b(?:Icarus\s+(?:moment|complex|flight)|(?:fl(?:y|ies|ew|own|ying))\s+too\s+close\s+to\s+the\s+sun)\b",
        "allusion",
        "Икар: погубить себя дерзостью, «подлететь слишком близко к солнцу»."
    ),
    idiom!(
        "ides of March",
        r"(?i)\bides\s+of\s+march\b",
        "allusion",
        "«мартовские иды» (день убийства Цезаря, 15 марта); не «мартовские идеи»."
    ),
    idiom!(
        "jam tomorrow",
        r"(?i)\bjam\s+tomorrow\b",
        "allusion",
        "Белая Королева: вечное «завтра», пустые посулы. «Кормить завтраками»."
    ),
    idiom!(
        "jekyll and hyde",
        r"(?i)\bjekyll\s+and\s+hyde\b",
        "allusion",
        "Стивенсон: респектабельность и зверь в одном. «Джекил и Хайд», «двуликий». Не «Джекилл и Хайдер»."
    ),
    idiom!(
        "Job's comforter",
        r"(?i)\b(?:(?-i:Job)['’]s\s+comforters?|patience\s+of\s+(?-i:Job))\b",
        "allusion",
        "Книга Иова: горе-утешитель, от которого только хуже; терпение Иова. Job здесь не «работа»."
    ),
    idiom!(
        "Judas kiss",
        r"(?i)\bJudas\s+(?:kiss|goat)\b",
        "allusion",
        "«Иудин поцелуй» — предательство под видом ласки; Judas goat — козёл-провокатор на бойне."
    ),
    idiom!(
        "kafkaesque",
        r"(?i)\bkafkaesque\b",
        "allusion",
        "Кафка: абсурдная бюрократия и вина без преступления. «Кафкианский». Не просто «странный»."
    ),
    idiom!(
        "lean and hungry look",
        r"(?i)\blean\s+and\s+hungry\s+look\b",
        "allusion",
        "«тощий и голодный вид» (Цезарь о Кассии); «опасный тип, который много думает»."
    ),
    idiom!(
        "lend me your ears",
        r"(?i)\blend\s+(?:me\s+)?(?:your\s+)?ears\b",
        "allusion",
        "«склоните слух / внимайте» (Марк Антоний); не «одолжите уши»."
    ),
    idiom!(
        "let them eat cake",
        r"(?i)\blet\s+them\s+eat\s+(?:cake|brioche)\b",
        "allusion",
        "Приписано Марии-Антуанетте: «Пусть едят пирожные» — чёрствость элит. Не «пусть едят торт»."
    ),
    idiom!(
        "look on my works",
        r"(?i)\blook\s+on\s+my\s+works\b",
        "allusion",
        "«взгляните на мои творения, о сильные» (Шелли, «Озимандия»); «гордыня власти»."
    ),
    idiom!(
        "lotus-eaters",
        r"(?i)\blotus[-\s]+eaters?\b",
        "allusion",
        "Гомер («Одиссея»): «лотофаги / беспечные мечтатели в забытьи». Не буквально «поедатели лотосов»."
    ),
    idiom!(
        "mad hatter",
        r"(?i)\b(?:mad\s+as\s+a\s+hatter|Mad\s+Hatter)\b",
        "allusion",
        "Кэрролл: Безумный Шляпник; mad as a hatter — «совсем с приветом»."
    ),
    idiom!(
        "man behind the curtain",
        r"(?i)\b(?:man|wizard)\s+behind\s+the\s+curtain\b",
        "allusion",
        "Волшебник Изумрудного города: самозванец за кулисами власти. «Гудвин за занавеской». Не «человек за шторой»."
    ),
    idiom!(
        "man Friday",
        r"(?i)\b(?:(?:my|his|her)\s+man\s+Friday|girl\s+Friday)\b",
        "allusion",
        "«Робинзон Крузо»: Пятница, верный помощник на все руки. Не «мужчина по пятницам»."
    ),
    idiom!(
        "mark of Cain",
        r"(?i)\bmark\s+of\s+cain\b",
        "allusion",
        "Библия (Быт. 4): «каинова печать / клеймо убийцы». Не «отметка Каина»."
    ),
    idiom!(
        "meet one's Waterloo",
        r"(?i)\b(?:meet|meets|meeting|met)\s+(?:my|your|his|her|its|our|their|one['’]s|someone['’]s)\s+waterloo\b",
        "allusion",
        "Наполеон при Ватерлоо. «Потерпеть сокрушительное поражение», «найти своё Ватерлоо». Не «встретить Ватерлоо»."
    ),
    idiom!(
        "memory hole",
        r"(?i)\bmemory\s+holes?\b",
        "allusion",
        "Оруэлл («1984»): «дыра памяти» — бесследное уничтожение неугодных фактов. Не «провал в памяти»."
    ),
    idiom!(
        "mess of pottage",
        r"(?i)\bmess\s+of\s+pottage\b",
        "allusion",
        "Библия (Быт. 25): «чечевичная похлёбка» — променять великое на мелочь. Не «беспорядок из супа»."
    ),
    idiom!(
        "method in madness",
        r"(?i)\bmethod\s+in\s+(?:the|his|her|their|my|your|our|this|that)\s+madness\b",
        "allusion",
        "Шекспир («Гамлет»): «в безумье есть система / своя логика». Не «метод в сумасшествии»."
    ),
    idiom!(
        "Micawber optimism",
        r"(?i)\b(?:Micawber(?:ish)?|something\s+will\s+turn\s+up)\b",
        "allusion",
        "Микобер: беспечная вера, что «что-нибудь да подвернётся»."
    ),
    idiom!(
        "Midas touch",
        r"(?i)\bmidas\s+touch\b",
        "allusion",
        "Греч. миф: «дар Мидаса / золотые руки в бизнесе» (всё превращает в золото). Не «прикосновение Мидаса»."
    ),
    idiom!(
        "miles to go before I sleep",
        r"(?i)\bmiles\s+to\s+go\s+before\s+I\s+sleep\b",
        "allusion",
        "«мне ещё долго идти» (Фрост); не буквально «мили до сна»."
    ),
    idiom!(
        "millstone around neck",
        r"(?i)\bmillstone\s+(?:around|round|about)\s+(?:one['’]s|his|her|their|my|your|our|the)\s+neck\b",
        "allusion",
        "Евангелие: «жёрнов на шее / тяжкое бремя». Не «мельничный камень вокруг шеи»."
    ),
    idiom!(
        "mind is its own place",
        r"(?i)\b(?:the\s+)?mind\s+is\s+its\s+own\s+place\b",
        "allusion",
        "«ум сам себе обитель» (Мильтон); не калька «разум — это своё место»."
    ),
    idiom!(
        "modern Prometheus",
        r"(?i)\b(?:modern\s+prometheus|frankenstein['’]s\s+monster)\b",
        "allusion",
        "Мэри Шелли: «современный Прометей / чудовище Франкенштейна» (создание, вышедшее из-под контроля творца)."
    ),
    idiom!(
        "more equal than others",
        r"(?i)\bmore\s+equal\s+than\s+(?:the\s+)?others\b",
        "allusion",
        "«Скотный двор» Оруэлла — «некоторые равнее других». Не исправляйте нарочитый абсурд на «имеют больше прав»."
    ),
    idiom!(
        "more in sorrow than in anger",
        r"(?i)\bmore\s+in\s+sorrow\s+than\s+(?:in\s+)?anger\b",
        "allusion",
        "В «Гамлете» так описан взгляд призрака. «Во взгляде было больше скорби, чем гнева». Не «больше в печали»."
    ),
    idiom!(
        "more things in heaven and earth",
        r"(?i)\bmore\s+things\s+in\s+heaven\s+and\s+earth\b",
        "allusion",
        "Гамлет обращается к Горацио — «Есть многое на свете, друг Горацио…». Не сводите things к «вещам»."
    ),
    idiom!(
        "mortal coil",
        r"(?i)\bmortal\s+coil\b",
        "allusion",
        "Шекспир («Гамлет»): «бренная оболочка / суета земная» (shuffle off ~ покинуть сей мир). Не «смертельная катушка»."
    ),
    idiom!(
        "necronomicon / innsmouth",
        r"(?i)\b(?:necronomicon|innsmouth|deep\s+ones|cthulhu|r['’]lyeh)\b",
        "allusion",
        "Мифы Ктулху: Некрономикон, Иннсмут, Глубоководные. Держать устоявшиеся имена, не переводить дословно."
    ),
    idiom!(
        "negative capability",
        r"(?i)\bnegative\s+capability\b",
        "allusion",
        "«негативная способность» (Китс: жить в неопределённости); не «отрицательная возможность»."
    ),
    idiom!(
        "non-Euclidean / eldritch",
        r"(?i)\b(?:non[-\s]+euclidean\s+(?:geometry|angles?|architecture|shapes?|space)|eldritch\s+(?:horror|abomination|terror|gods?|creatures?))\b",
        "allusion",
        "Лавкрафт: «неевклидова геометрия / хтонический, потусторонний ужас». Не «странный ужас»."
    ),
    idiom!(
        "of mice and men",
        r"(?i)\bof\s+mice\s+and\s+men\b",
        "allusion",
        "«О мышах и людях» (Стейнбек, из Бёрнса); не «о мышах и мужчинах»."
    ),
    idiom!(
        "of the people by the people",
        r"(?i)\bof\s+the\s+people[,\s]+by\s+the\s+people\b",
        "allusion",
        "«из народа, народом» (Линкольн); не калька «людьми и для людей»."
    ),
    idiom!(
        "once more unto the breach",
        r"(?i)\bonce\s+more\s+unto\s+the\s+breach\b",
        "allusion",
        "«ещё раз в пролом!» (Генрих V); «вперёд, в атаку»; не «в брешь»."
    ),
    idiom!(
        "Orwellian newspeak",
        r"(?i)\b(?:doublethink|newspeak|thought[-\s]?crimes?|thought\s+police)\b",
        "allusion",
        "«1984»: двоемыслие, новояз, мыслепреступление, полиция мыслей. Берите устоявшиеся термины."
    ),
    idiom!(
        "out, damned spot",
        r"(?i)\bout,?\s+damned\s+spot\b",
        "allusion",
        "Шекспир («Макбет»): «Прочь, проклятое пятно!» — муки совести. Не «выйди, чёртово место»."
    ),
    idiom!(
        "pearls before swine",
        r"(?i)\b(?:cast|casts|casting|throw|throws|threw|thrown|throwing)\s+pearls\s+before\s+swine\b",
        "allusion",
        "Евангелие (Мф. 7): «метать бисер перед свиньями». Не «бросать жемчуг перед свиньями»."
    ),
    idiom!(
        "pen is mightier than the sword",
        r"(?i)\b(?:the\s+)?pen\s+is\s+mightier\s+than\s+the\s+sword\b",
        "allusion",
        "«перо сильнее меча» (Бульвер-Литтон); не «ручка могущественнее»."
    ),
    idiom!(
        "pit and the pendulum",
        r"(?i)\bpit\s+and\s+(?:the\s+)?pendulum\b",
        "allusion",
        "Эдгар По: «Колодец и маятник» — метафора медленной, неотвратимой пытки или ловушки. Не «яма и маятник»."
    ),
    idiom!(
        "Please, sir, I want some more",
        r"(?i)\bplease,?\s+sir,?\s+i(?:\s+want|\s+would\s+like|['’]d\s+like)\s+some\s+more\b",
        "allusion",
        "У Диккенса Оливер Твист просит добавки — «Пожалуйста, сэр, я хочу ещё». Не теряйте робкую вежливость сироты."
    ),
    idiom!(
        "potemkin village",
        r"(?i)\bpotemkin\s+villages?\b",
        "allusion",
        "«Потёмкинские деревни»: показуха, фасад благополучия. Не «деревня Потёмкина»."
    ),
    idiom!(
        "prodigal return",
        r"(?i)\b(?:prodigal\s+(?:son|daughter|child|brother|sister)|return\s+of\s+the\s+prodigal)\b",
        "allusion",
        "Евангелие: блудный сын/дочь, раскаявшийся беглец. Не «расточительный сын»."
    ),
    idiom!(
        "prodigal son",
        r"(?i)\bprodigal\s+(?:sons?|daughters?|child(?:ren)?)\b",
        "allusion",
        "Евангелие (Лк. 15): «блудный сын (дочь)». Не «расточительный сын»."
    ),
    idiom!(
        "protest too much",
        r"(?i)\b(?:doth\s+protest|protest(?:s|ed|ing)?)\s+too\s+much\b",
        "allusion",
        "«Гамлет»: слишком горячо отрицает — значит, врёт. Не «слишком много протестует»."
    ),
    idiom!(
        "quoth the raven / nevermore",
        r"(?i)\b(?:quoth\s+the\s+raven|raven\s+(?:said|croaked)\s+nevermore)\b",
        "allusion",
        "Эдгар По («Ворон»): «Каркнул Ворон: «Никогда!» / «Nevermore!»». Переводите в стиле классических переводов По."
    ),
    idiom!(
        "rabbit hole",
        r"(?i)\b(?:down|into)\s+(?:the|a|that)\s+rabbit[-\s]?hole\b",
        "allusion",
        "Кэрролл: кроличья нора — затягивающее погружение. «Провалиться с головой», не всегда буквально."
    ),
    idiom!(
        "Red Queen's race",
        r"(?i)\bred\s+queen(?:['’]s)?\s+race\b",
        "allusion",
        "«Бег на месте» — бежать изо всех сил, чтобы не отстать. У Кэрролла в переводе Демуровой это Чёрная Королева, не Червонная."
    ),
    idiom!(
        "reign in hell",
        r"(?i)\b(?:better\s+to\s+)?reign\s+in\s+hell\b",
        "allusion",
        "«лучше царствовать в аду, чем служить в раю» (Мильтон); не «править в аду»."
    ),
    idiom!(
        "road not taken",
        r"(?i)\broad\s+not\s+taken\b",
        "allusion",
        "«дорога, не выбранная мной» (Фрост); «иной путь, который не выбрал»."
    ),
    idiom!(
        "road to Damascus",
        r"(?i)\b(?:road\s+to\s+damascus|damascene\s+conversion)\b",
        "allusion",
        "Как Савл по пути в Дамаск, «внезапно прозреть», «в корне переменить взгляды». Не сводите к поездке в Сирию."
    ),
    idiom!(
        "Room 101",
        r"(?i)\bRoom\s+101\b",
        "allusion",
        "Оруэлл: комната 101, средоточие худшего личного страха. Номер не менять."
    ),
    idiom!(
        "rose by any other name",
        r"(?i)\b(?:a\s+)?rose\s+by\s+any\s+other\s+name\b",
        "allusion",
        "«роза и под другим названием пахнет розой» (Ромео и Джульетта); не буквально."
    ),
    idiom!(
        "rosy-fingered dawn",
        r"(?i)\brosy(?:[-‐‑–]|\s+)fingered\s+(?:dawn|eos)\b",
        "allusion",
        "Гомеровский образ утренней зари. «Розоперстая Эос», «розовоперстая заря». Не «рассвет с розовыми пальцами»."
    ),
    idiom!(
        "rotten in Denmark",
        r"(?i)\bsomething\s+(?:is\s+|was\s+)?rotten\s+in\s+(?:the\s+state\s+of\s+)?Denmark\b",
        "allusion",
        "«Гамлет»: «Прогнило что-то в Датском королевстве» — тут что-то нечисто. Держите цитатную форму."
    ),
    idiom!(
        "rough beast",
        r"(?i)\brough\s+beast\b",
        "allusion",
        "«грубый зверь» (Йейтс: «какое чудовище...»); не «грубое животное»."
    ),
    idiom!(
        "salad days",
        r"(?i)\bsalad\s+days\b",
        "allusion",
        "Шекспир («Антоний и Клеопатра»): «зелёная юность / пора неопытности». Не «салатные дни»."
    ),
    idiom!(
        "salt of the earth",
        r"(?i)\bsalt\s+of\s+the\s+earth\b",
        "allusion",
        "Евангелие (Мф. 5): «соль земли» — лучшие, простые и надёжные люди. Не «соль планеты»."
    ),
    idiom!(
        "Scylla and Charybdis",
        r"(?i)\bscylla\s+and\s+charybdis\b",
        "allusion",
        "Гомер («Одиссея»): «между Сциллой и Харибдой» — выбор из двух зол. Следите за русской орфографией имён."
    ),
    idiom!(
        "sea change",
        r"(?i)\bsea[-\s]+changes?\b",
        "allusion",
        "Шекспир («Буря»): «коренной перелом / разительная перемена». Не «морское изменение»."
    ),
    idiom!(
        "shibboleth",
        r"(?i)\bshibboleths?\b",
        "allusion",
        "Библия (Суд. 12): «шибболет», речевой пароль «свой–чужой» или устаревшая догма. Уточняйте по контексту."
    ),
    idiom!(
        "siren song",
        r"(?i)\bsiren(?:['’]s|s['’])?\s+(?:songs?|calls?|lures?)\b",
        "allusion",
        "Гомер («Одиссея»): «пение сирен / губительный соблазн». Не «песня сирены (сигнализации)»."
    ),
    idiom!(
        "slings and arrows",
        r"(?i)\bslings\s+and\s+arrows\b",
        "allusion",
        "Шекспир («Гамлет»): «удары и стрелы судьбы», жизненные невзгоды. Не «рогатки и стрелы»."
    ),
    idiom!(
        "slouching towards Bethlehem",
        r"(?i)\bslouch(?:ing)?\s+towards?\s+Bethlehem\b",
        "allusion",
        "«бредёт/ползёт к Вифлеему» (Йейтс); образ надвигающегося хаоса."
    ),
    idiom!(
        "soma holiday",
        r"(?i)\bsoma(?:[-‐‑]|\s+)holidays?\b",
        "allusion",
        "У Хаксли «сомоотдых» — бегство от действительности с помощью сомы. Не «праздник сомы»."
    ),
    idiom!(
        "something is rotten in Denmark",
        r"(?i)\bsomething(?:\s+is|['’]s)\s+rotten\s+in\s+(?:the\s+state\s+of\s+)?denmark\b",
        "allusion",
        "«Гамлет» — «Неладно что-то в Датском королевстве». Намёк на скрытое зло, не на запах гнили."
    ),
    idiom!(
        "something rotten in the state",
        r"(?i)\bsomething\s+(?:is\s+)?rotten\s+in\s+the\s+state\b",
        "allusion",
        "Шекспир («Гамлет»): «подгнило что-то в датском королевстве / неладно в королевстве». Не «что-то тухлое в штате»."
    ),
    idiom!(
        "something wicked this way comes",
        r"(?i)\bsomething\s+wicked\s+this\s+way\s+comes\b",
        "allusion",
        "«идёт сюда что-то злое» (Макбет); не «нечто злое идёт этой дорогой»."
    ),
    idiom!(
        "sound and fury",
        r"(?i)\bsound\s+and\s+fury\b",
        "allusion",
        "Шекспир («Макбет») и Фолкнер: «шум и ярость», пустой пафос. Сохраняйте узнаваемую формулу, не «звук и гнев»."
    ),
    idiom!(
        "star-crossed",
        r"(?i)\bstar[-\s]+crossed(?:\s+lovers?)?\b",
        "allusion",
        "Шекспир («Ромео и Джульетта»): «обречённые судьбой / роковые (влюблённые)». Не «перечёркнутые звёздами»."
    ),
    idiom!(
        "strange bedfellows",
        r"(?i)\bstrange\s+bedfellows\b",
        "allusion",
        "«странные союзники / попутчики» (Шекспир, «Буря»); не «странные соседи по койке»."
    ),
    idiom!(
        "such stuff as dreams are made on",
        r"(?i)\bstuff\s+(?:as|that)\s+dreams\s+are\s+made\s+(?:on|of)\b",
        "allusion",
        "«из чего сотканы сны» (Шекспир, «Буря»); не «материал снов»."
    ),
    idiom!(
        "sweet sorrow",
        r"(?i)\bparting\s+is\s+such\s+sweet\s+sorrow\b",
        "allusion",
        "«сладкая печаль расставания» (Ромео и Джульетта); не «сладкое горе»."
    ),
    idiom!(
        "swords into plowshares",
        r"(?i)\bswords\s+into\s+(?:plow|plough)shares\b",
        "allusion",
        "У Исайи — «перековать мечи на орала», перейти от войны к мирному труду. В цитате не заменяйте орала плугами."
    ),
    idiom!(
        "tale told by an idiot",
        r"(?i)\btale\s+told\s+by\s+an\s+idiot\b",
        "allusion",
        "«история, рассказанная идиотом» (Макбет о жизни); «пустой шум»; не «сказка идиота»."
    ),
    idiom!(
        "the best of times, the worst of times",
        r"(?i)\b(?:it\s+was\s+)?the\s+best\s+of\s+times(?:[,.;:]?\s+|(?:\s+)?[—–](?:\s+)?)(?:it\s+was\s+)?the\s+worst\s+of\s+times\b",
        "allusion",
        "Зачин «Повести о двух городах» Диккенса. «Это были лучшие времена, это были худшие времена». Не сглаживайте повтор."
    ),
    idiom!(
        "the die is cast",
        r"(?i)\b(?:the\s+)?die\s+is\s+cast\b",
        "allusion",
        "«жребий брошен» (Светоний о Цезаре); не «кубик брошен»."
    ),
    idiom!(
        "the emperor's new clothes",
        r"(?i)\b(?:the\s+)?emperor['’]s\s+new\s+clothes\b",
        "allusion",
        "Сказка Андерсена «Новое платье короля». О всеобщем притворстве — «А король-то голый!» Не «обновки императора»."
    ),
    idiom!(
        "the game is afoot",
        r"(?i)\bthe\s+game(?:\s+is|['’]s)\s+afoot\b",
        "allusion",
        "Шекспир и Шерлок Холмс — «Охота началась!», «Игра началась!» У Холмса это азарт погони, не партия в настольную игру."
    ),
    idiom!(
        "the horror, the horror",
        r"(?i)\b(?:the\s+)?horror[,\s!]+(?:the\s+)?horror\b",
        "allusion",
        "«ужас, ужас» (Конрад, «Сердце тьмы»); не «хоррор-хоррор»."
    ),
    idiom!(
        "the lady doth protest too much",
        r"(?i)\bthe\s+lady\s+(?:doth\s+protest|protests)\s+too\s+much\b",
        "allusion",
        "В «Гамлете» дама «слишком уж усердно клянётся». В споре — «уж больно рьяно отпирается», не «устраивает протест»."
    ),
    idiom!(
        "the lion's den",
        r"(?i)\b(?:the\s+)?lion(?:['’]s|s['’])\s+den\b",
        "allusion",
        "Как Даниил во львином рву. «Попасть в львиный ров», «сунуться в логово врага». Не «львиная берлога»."
    ),
    idiom!(
        "the Masque of the Red Death",
        r"(?i)\b(?:the\s+)?masque\s+of\s+the\s+red\s+death\b",
        "allusion",
        "У По «Маска Красной смерти». В самом рассказе masque может значить «маскарад». Не «красная смертельная маска»."
    ),
    idiom!(
        "the milk of human kindness",
        r"(?i)\b(?:the\s+)?milk\s+of\s+human\s+kindness\b",
        "allusion",
        "Леди Макбет упрекает мужа в мягкосердечии. «Молоко людской доброты», «слишком добр». Не «молоко гуманности»."
    ),
    idiom!(
        "the powers that be",
        r"(?i)\bthe\s+powers\s+that\s+be\b",
        "allusion",
        "«Сильные мира сего», «начальство», «власть имущие». Не «силы, которые есть»."
    ),
    idiom!(
        "the rest is silence",
        r"(?i)\b(?:the\s+)?rest\s+is\s+silence\b",
        "allusion",
        "«дальше — тишина / молчание» (последние слова Гамлета); не «остаток — это тишина»."
    ),
    idiom!(
        "the scales fell from his eyes",
        r"(?i)\b(?:the\s+)?scales\s+(?:fall|fell|have\s+fallen|had\s+fallen|falling)\s+(?:from|off)\s+(?:my|your|his|her|its|our|their|one['’]s|someone['’]s)\s+eyes\b",
        "allusion",
        "Как при прозрении Савла, «пелена спала с глаз», «словно чешуя с глаз упала». Не «весы»."
    ),
    idiom!(
        "the still small voice",
        r"(?i)\b(?:the\s+)?still,?\s+small\s+voice\b",
        "allusion",
        "Библейское «веяние тихого ветра» у Илии, в прозе «тихий голос совести». Не «всё ещё слабый голос»."
    ),
    idiom!(
        "the way of all flesh",
        r"(?i)\b(?:the\s+)?way\s+of\s+all\s+flesh\b",
        "allusion",
        "Библейский оборот о смерти. «Путь всякой плоти», у Батлера «Путь всей плоти». Не «дорога всех живых» в названии."
    ),
    idiom!(
        "the winter of our discontent",
        r"(?i)\b(?:the\s+)?winter\s+of\s+our\s+discontent\b",
        "allusion",
        "«Ричард III», затем Стейнбек. «Зима тревоги нашей» отсылает к роману. Не сглаживайте до «трудной зимы»."
    ),
    idiom!(
        "there's the rub",
        r"(?i)\bthere(?:['’]s|\s+is)\s+the\s+rub\b",
        "allusion",
        "«вот загвоздка / вот где собака зарыта» (Гамлет); не «вот натирание»."
    ),
    idiom!(
        "thing of beauty",
        r"(?i)\bthing\s+of\s+beauty\s+is\s+a\s+joy\s+(?:forever|for\s+ever)\b",
        "allusion",
        "«прекрасное навек радует» (Китс); «красота вечна»."
    ),
    idiom!(
        "things fall apart",
        r"(?i)\bthings\s+fall\s+apart\b",
        "allusion",
        "«всё рушится» (Йейтс; Ачебе); не «вещи разваливаются»."
    ),
    idiom!(
        "thirty pieces of silver",
        r"(?i)\b(?:thirty|30)\s+pieces\s+of\s+silver\b",
        "allusion",
        "Евангелие (Мф. 26): «тридцать сребреников» — цена предательства. Не «тридцать кусков серебра»."
    ),
    idiom!(
        "thought police",
        r"(?i)\bthought\s+(?:police|crimes?)\b",
        "allusion",
        "Оруэлл («1984»): «полиция мыслей / мыслепреступление». Не «мыслительная полиция»."
    ),
    idiom!(
        "through a glass darkly",
        r"(?i)\bthrough\s+a\s+glass,?\s+darkly\b",
        "allusion",
        "У апостола Павла «как бы сквозь тусклое стекло» — видеть смутно, знать лишь отчасти. Не «через тёмный стакан»."
    ),
    idiom!(
        "through the looking-glass",
        r"(?i)\bthrough\s+the\s+looking[-\s]+glass\b",
        "allusion",
        "Кэрролл: «в Зазеркалье» — мир навыворот, абсурдная реальность. Не «через зеркальное стекло»."
    ),
    idiom!(
        "tilt at windmills",
        r"(?i)\btilt(?:s|ed|ing)?\s+at\s+windmills\b",
        "allusion",
        "Дон Кихот: сражаться с ветряными мельницами, с мнимым врагом."
    ),
    idiom!(
        "to the manner born",
        r"(?i)\bto\s+the\s+(?:manner|manor)\s+born\b",
        "allusion",
        "Шекспир («Гамлет»): «привычный с колыбели / прирождённый». Не «рождённый для манер»."
    ),
    idiom!(
        "toil and trouble",
        r"(?i)\btoil\s+and\s+trouble\b",
        "allusion",
        "«хлопоты и беда» (ведьмы в «Макбете»); не «труд и неприятности»."
    ),
    idiom!(
        "tower of Babel",
        r"(?i)\btower\s+of\s+babel\b",
        "allusion",
        "Библия (Быт. 11): «Вавилонская башня / вавилонское столпотворение». Не «башня Бабеля»."
    ),
    idiom!(
        "uneasy lies the head",
        r"(?i)\buneasy\s+(?:lies|is)\s+the\s+head\b",
        "allusion",
        "«тяжела шапка Мономаха» (Генрих IV о короне); не «голова лежит неспокойно»."
    ),
    idiom!(
        "violent delights",
        r"(?i)\bviolent\s+delights\b",
        "allusion",
        "«неистовые утехи» (Ромео и Джульетта: и конец неистов); не «жестокая радость»."
    ),
    idiom!(
        "voice in the wilderness",
        r"(?i)\bvoice\s+(?:crying\s+)?in\s+the\s+wilderness\b",
        "allusion",
        "Библия (Ис. 40): «глас вопиющего в пустыне». Не «голос в дикой природе»."
    ),
    idiom!(
        "wash hands of",
        r"(?i)\bwash(?:es|ed|ing)?\s+(?:my|his|her|their|our|your)\s+hands\s+of\b",
        "allusion",
        "Пилат: умыть руки, снять с себя ответственность. Не «вымыть руки от»."
    ),
    idiom!(
        "we happy few",
        r"(?i)\b(?:we\s+few[,\s]+we\s+happy\s+few|we\s+happy\s+few)\b",
        "allusion",
        "«мы немногие, мы счастливцы» (Генрих V); не «мы счастливые немногие»."
    ),
    idiom!(
        "what's past is prologue",
        r"(?i)\bwhat(?:['’]s|\s+is)\s+past\s+is\s+prologue\b",
        "allusion",
        "«что было, то прелюдия» (Шекспир, «Буря»); не «прошлое — это пролог»."
    ),
    idiom!(
        "wine-dark sea",
        r"(?i)\bwine(?:[-‐‑–]|\s+)dark\s+sea\b",
        "allusion",
        "Гомеровский эпитет — «винноцветное море», «море цвета тёмного вина». Не «пьяное море»."
    ),
    idiom!(
        "winter of discontent",
        r"(?i)\bwinter\s+of\s+(?:our|their|his|her|my)\s+discontent\b",
        "allusion",
        "«Ричард III»: «зима тревоги нашей», пора смуты. В Британии ещё и забастовки 1978–79 гг."
    ),
    // --- idiom ---
    idiom!(
        "800-pound gorilla",
        r"(?i)\b(?:800|eight[-\s]hundred)[-\s]pound\s+gorilla\b",
        "idiom",
        "Игрок, с которым никто не спорит. «Главная сила на рынке». Не «горилла весом 360 кг»."
    ),
    idiom!(
        "a blessing in disguise",
        r"(?i)\bblessing\s+in\s+disguise\b",
        "idiom",
        "«благо под личиной несчастья / не было бы счастья, да несчастье помогло»; не «благословение в маске»."
    ),
    idiom!(
        "a bolt from the blue",
        r"(?i)\b(?:a\s+)?bolt\s+(?:from|out\s+of)\s+(?:the|a\s+clear)\s+blue(?:\s+sky)?\b",
        "idiom",
        "О внезапном известии — «как гром среди ясного неба», «как обухом по голове». Bolt здесь молния, не болт."
    ),
    idiom!(
        "a bridge too far",
        r"(?i)\bbridge\s+too\s+far\b",
        "idiom",
        "Перебор, шаг за гранью возможного. «Это уже перебор», «слишком далеко зашли». Не «мост слишком далеко»."
    ),
    idiom!(
        "a dime a dozen",
        r"(?i)\b(?:a\s+)?dime\s+a\s+dozen\b",
        "idiom",
        "«пруд пруди / грош цена»; не «десять центов за дюжину»."
    ),
    idiom!(
        "a drop in the bucket",
        r"(?i)\bdrop\s+in\s+the\s+(?:bucket|ocean)\b",
        "idiom",
        "«капля в море»; не «капля в ведре»."
    ),
    idiom!(
        "a far cry from",
        r"(?i)\b(?:a\s+)?far\s+cry\s+from\b",
        "idiom",
        "О большой разнице — «это далеко не…», «до этого ему ещё далеко». Не «далёкий крик»."
    ),
    idiom!(
        "a fish out of water",
        r"(?i)\bfish\s+out\s+of\s+water\b",
        "idiom",
        "«не в своей тарелке / как рыба на суше»; не «рыба вне воды»."
    ),
    idiom!(
        "a hard nut to crack",
        r"(?i)\bhard\s+nut\s+to\s+crack\b",
        "idiom",
        "«крепкий орешек»; не «твёрдый орех, который надо расколоть»."
    ),
    idiom!(
        "a leopard can't change its spots",
        r"(?i)\bleopard\s+(?:can['’]t|cannot)\s+change\s+its\s+spots\b",
        "idiom",
        "«горбатого могила исправит / натура своё берёт»; не «леопард не сменит пятен»."
    ),
    idiom!(
        "a mountain out of a molehill",
        r"(?i)\b(?:make\s+|makes\s+|made\s+|making\s+)?a\s+mountain\s+out\s+of\s+a\s+molehill\b",
        "idiom",
        "«делать из мухи слона»; не «гора из кротовой кучки»."
    ),
    idiom!(
        "a penny for your thoughts",
        r"(?i)\bpenny\s+for\s+(?:your|his|her|their)\s+thoughts\b",
        "idiom",
        "«о чём задумался? / поделись мыслью»; не «пенни за твои мысли»."
    ),
    idiom!(
        "a slap on the wrist",
        r"(?i)\bslap\s+on\s+the\s+wrist\b",
        "idiom",
        "«лёгкое наказание / по рукам и всё»; не «шлепок по запястью»."
    ),
    idiom!(
        "a snowball's chance in hell",
        r"(?i)\bsnowball['’]s\s+chance\s+in\s+hell\b",
        "idiom",
        "«без малейшего шанса / как снег в аду»; не «снежный ком в аду»."
    ),
    idiom!(
        "above board",
        r"(?i)\babove[-\s]board\b",
        "idiom",
        "Честно, открыто, без подвоха. «Всё чисто», «без двойного дна». Не «над доской»."
    ),
    idiom!(
        "above one's pay grade",
        r"(?i)\babove\s+(?:my|your|his|her|their|our|one['’]s)\s+pay\s+grade\b",
        "idiom",
        "Корп./военн.: «не моего ума дело / выше моей компетенции / мне за это не платят». Не «выше разряда зарплаты»."
    ),
    idiom!(
        "ace up one's sleeve",
        r"(?i)\bace\s+up\s+(?:one['’]s|his|her|their|my|your)\s+sleeve\b",
        "idiom",
        "«козырь в рукаве»; не «туз вверх по рукаву»."
    ),
    idiom!(
        "across the board",
        r"(?i)\bacross(?:[-‐‑]|\s+)the(?:[-‐‑]|\s+)board\b",
        "idiom",
        "«По всем статьям», «для всех без исключения». О повышении цен или сокращениях, не о движении поперёк доски."
    ),
    idiom!(
        "add fuel to the fire",
        r"(?i)\badd(?:s|ed|ing)?\s+fuel\s+to\s+the\s+(?:fire|flames)\b",
        "idiom",
        "«подливать масла в огонь»; не «добавлять топливо в огонь»."
    ),
    idiom!(
        "add insult to injury",
        r"(?i)\badd(?:s|ed|ing)?\s+insult\s+to\s+injury\b",
        "idiom",
        "В довершение всех бед, мало того — ещё и. Не «добавить оскорбление к травме»."
    ),
    idiom!(
        "against all odds",
        r"(?i)\bagainst\s+all\s+odds\b",
        "idiom",
        "«вопреки всему / несмотря ни на что»; не «против всех шансов»."
    ),
    idiom!(
        "all hands on deck",
        r"(?i)\ball\s+hands\s+on\s+deck\b",
        "idiom",
        "«все наверх / мобилизовать всех»; не «все руки на палубе»."
    ),
    idiom!(
        "apples and oranges",
        r"(?i)\bapples\s+and\s+oranges\b",
        "idiom",
        "«сравнивать несравнимое / это разные вещи»; не «яблоки и апельсины»."
    ),
    idiom!(
        "arm and a leg",
        r"(?i)\b(?:cost|costs|costing|paid|pay|charge[sd]?)\s+(?:[a-z'’-]+\s+){0,2}an\s+arm\s+and\s+a\s+leg\b",
        "idiom",
        "Стоить бешеных денег, «влететь в копеечку». Не «руку и ногу»."
    ),
    idiom!(
        "as the crow flies",
        r"(?i)\bas\s+the\s+crow\s+flies\b",
        "idiom",
        "«по прямой / напрямик»; не «как летит ворона»."
    ),
    idiom!(
        "at one's wits' end",
        r"(?i)\bat\s+(?:one['’]s|his|her|their|my|your|our)\s+wits['’]?\s+end\b",
        "idiom",
        "«на пределе / ума не приложу»; не «в конце своих умов»."
    ),
    idiom!(
        "at the drop of a hat",
        r"(?i)\bat\s+the\s+drop\s+of\s+a\s+hat\b",
        "idiom",
        "«по первому знаку / в любой момент»; не «при падении шляпы»."
    ),
    idiom!(
        "at the eleventh hour",
        r"(?i)\bat\s+the\s+eleventh\s+hour\b",
        "idiom",
        "«в последний момент / в одиннадцатом часу»; не «в одиннадцать часов»."
    ),
    idiom!(
        "at the end of my rope",
        r"(?i)\b(?:at\s+the\s+end\s+of|end\s+of)\s+(?:my|his|her|their|your|our)\s+(?:rope|tether)\b",
        "idiom",
        "Сил и терпения больше нет. «Я на пределе», «всё, край». Не «на конце верёвки»."
    ),
    idiom!(
        "back of the envelope",
        r"(?i)\bback(?:[-‐‑]|\s+)of(?:[-‐‑]|\s+)(?:the|an)(?:[-‐‑]|\s+)envelope\b",
        "idiom",
        "О расчёте на скорую руку — «прикинуть на глазок», «по грубой оценке». Не добавляйте конверт, если расчёт устный."
    ),
    idiom!(
        "back to the drawing board",
        r"(?i)\bback\s+to\s+the\s+drawing\s+board\b",
        "idiom",
        "План провалился — «начинаем с нуля», «придётся всё переделать». Не «назад к чертёжной доске»."
    ),
    idiom!(
        "bad optics",
        r"(?i)\b(?:bad|terrible|poor|good|awful|political)\s+optics\b",
        "idiom",
        "Как это выглядит со стороны, репутационно. «Плохо смотрится», «дурной сигнал». Не «плохая оптика»."
    ),
    idiom!(
        "ball in your court",
        r"(?i)\b(?:the\s+)?ball\s+is\s+(?:now\s+)?in\s+(?:your|his|her|their|my|our)\s+court\b",
        "idiom",
        "Ваш ход, слово за вами. Не «мяч на вашем корте» без нужды."
    ),
    idiom!(
        "ball is in your court",
        r"(?i)\bball(?:['’]s|\s+is|\s+was)\s+in\s+(?:your|my|his|her|their|our)\s+court\b",
        "idiom",
        "Идиома: «теперь ход за тобой / слово за вами». Не «мяч на твоём корте»."
    ),
    idiom!(
        "band-aid fix",
        r"(?i)\bband[-\s]aid\s+(?:fix|solution|approach|measure)s?\b",
        "idiom",
        "Временная заплатка вместо решения. «Заткнуть пластырем», «полумера». Не «лейкопластырное решение»."
    ),
    idiom!(
        "baptism by fire",
        r"(?i)\bbaptism\s+(?:by|of)\s+fire\b",
        "idiom",
        "«боевое крещение»; не «крещение огнём»."
    ),
    idiom!(
        "beat a dead horse",
        r"(?i)\b(?:beat|beats|beating|beaten)\s+(?:a\s+)?dead\s+horse\b",
        "idiom",
        "«переливать из пустого в порожнее / толочь воду в ступе»; не «бить дохлую лошадь»."
    ),
    idiom!(
        "beat around the bush",
        r"(?i)\b(?:beat|beats|beating)\s+(?:around|about)\s+the\s+bush\b",
        "idiom",
        "Идиома: «ходить вокруг да около / тянуть резину». Не «бить вокруг куста»."
    ),
    idiom!(
        "behind the eight ball",
        r"(?i)\bbehind\s+the\s+eight\s+ball\b",
        "idiom",
        "«в проигрышном положении / невыгодная ситуация»; не «за восьмым шаром»."
    ),
    idiom!(
        "below the belt",
        r"(?i)\b(?:hit(?:ting)?|blow|punch|that\s+was)\s+(?:[a-z'’-]+\s+){0,1}below\s+the\s+belt\b",
        "idiom",
        "Удар ниже пояса: подло, нечестно."
    ),
    idiom!(
        "bend over backwards",
        r"(?i)\b(?:bend|bends|bending|bent)\s+over\s+backwards\b",
        "idiom",
        "«из кожи вон лезть / стараться изо всех сил»; не «сгибаться назад»."
    ),
    idiom!(
        "between a rock and a hard place",
        r"(?i)\bbetween\s+a\s+rock\s+and\s+a\s+hard\s+place\b",
        "idiom",
        "«между молотом и наковальней / без выбора»; не «между камнем и твёрдым местом»."
    ),
    idiom!(
        "beyond a shadow of a doubt",
        r"(?i)\bbeyond\s+(?:a\s+)?shadow\s+of\s+(?:a\s+)?doubt\b",
        "idiom",
        "«вне всяких сомнений»; не «за тенью сомнения»."
    ),
    idiom!(
        "big fish in a small pond",
        r"(?i)\bbig\s+fish\s+in\s+a\s+small\s+pond\b",
        "idiom",
        "«первая скрипка в захолустье / царёк на маленьком болоте»; не «большая рыба в пруду»."
    ),
    idiom!(
        "bird in the hand",
        r"(?i)\bbird\s+in\s+the\s+hand\b",
        "idiom",
        "«лучше синица в руках» (чем журавль в небе); не «птица в руке»."
    ),
    idiom!(
        "bite the dust",
        r"(?i)\b(?:bite|bites|biting|bit|bitten)\s+the\s+dust\b",
        "idiom",
        "«погибнуть / потерпеть крах / кусать землю»; не «кусать пыль»."
    ),
    idiom!(
        "bite the hand that feeds you",
        r"(?i)\b(?:bite|bites|biting|bit|bitten)\s+the\s+hand\s+that\s+feeds\b",
        "idiom",
        "«платить неблагодарностью / рубить сук, на котором сидишь»; не «кусать кормящую руку»."
    ),
    idiom!(
        "black site",
        r"(?i)\bblack\s+sites?\b",
        "idiom",
        "Секретная тюрьма или объект вне закона. «Секретный объект», «чёрная тюрьма». Не «чёрный сайт»."
    ),
    idiom!(
        "black swan",
        r"(?i)\bblack\s+swan\b",
        "idiom",
        "«редкое непредсказуемое событие» (Талеб); не «чёрный лебедь» без пояснения."
    ),
    idiom!(
        "blow hot and cold",
        r"(?i)\bblow(?:s|ing)?\s+hot\s+and\s+cold\b",
        "idiom",
        "«то да, то нет / семь пятниц на неделе»; не «дуть то горячим, то холодным»."
    ),
    idiom!(
        "blow off steam",
        r"(?i)\b(?:blow|blows|blew|blowing|let|lets|letting)\s+off\s+(?:some\s+)?steam\b",
        "idiom",
        "Выпустить пар, разрядиться."
    ),
    idiom!(
        "blow one's cover",
        r"(?i)\b(?:blow|blows|blew|blown|blowing)\s+(?:(?:my|your|his|her|its|our|their|one['’]s|someone['’]s)|[a-z]+['’]s|the\s+agent['’]s)\s+cover\b",
        "idiom",
        "«Выдать себя», «раскрыть чужую легенду». Не «взорвать укрытие»."
    ),
    idiom!(
        "blowback",
        r"(?i)\bblowback\b",
        "idiom",
        "Отдача от тайных операций, последствия бумерангом. «Бумеранг», «удар по своим». Не «обратный выдув»."
    ),
    idiom!(
        "boil the ocean",
        r"(?i)\b(?:boil|boils|boiled|boiling)\s+the\s+ocean\b",
        "idiom",
        "Корп. сленг: «пытаться объять необъятное / браться за невыполнимое». Не «кипятить океан»."
    ),
    idiom!(
        "boiling frog",
        r"(?i)\bboiling\s+frog\b",
        "idiom",
        "«лягушка в кипятке — привыкание к медленной опасности»; не «кипящая лягушка»."
    ),
    idiom!(
        "bone of contention",
        r"(?i)\bbone\s+of\s+contention\b",
        "idiom",
        "«яблоко раздора / предмет спора»; не «кость спора»."
    ),
    idiom!(
        "boots on the ground",
        r"(?i)\bboots\s+on\s+the\s+ground\b",
        "idiom",
        "Военн./бизнес: «наземные силы / люди на местах / живая сила». Не «сапоги на земле»."
    ),
    idiom!(
        "born with a silver spoon",
        r"(?i)\bborn\s+with\s+a\s+silver\s+spoon\b",
        "idiom",
        "«родиться с золотой ложкой во рту / в рубашке»; не «с серебряной ложкой»."
    ),
    idiom!(
        "bottom line",
        r"(?i)\b(?:the\s+)?bottom\s+line\b",
        "idiom",
        "«итог / суть / чистая прибыль»; не «нижняя строка»."
    ),
    idiom!(
        "break a leg",
        r"(?i)\bbreak\s+a\s+leg\b",
        "idiom",
        "Перед выступлением: «ни пуха ни пера». Проверьте, не настоящий ли это перелом."
    ),
    idiom!(
        "break cover",
        r"(?i)\b(?:break|breaks|breaking|broke|broken)\s+cover\b",
        "idiom",
        "«Выскочить из укрытия», о тайном агенте «обнаружить себя». Не «сломать прикрытие»."
    ),
    idiom!(
        "break new ground",
        r"(?i)\b(?:break|breaks|breaking|broke|broken)\s+(?:new|fresh)\s+ground\b",
        "idiom",
        "«прокладывать новое / совершать прорыв»; не «ломать землю»."
    ),
    idiom!(
        "breathe down someone's neck",
        r"(?i)\b(?:breathe|breathes|breathing|breathed)\s+down\s+(?:one['’]s|his|her|their|my|your)\s+neck\b",
        "idiom",
        "«дышать в затылок / стоять над душой»; не «дышать вниз по шее»."
    ),
    idiom!(
        "bring to the table",
        r"(?i)\b(?:(?:bring|brings|bringing|brought)\s+(?:something|nothing|anything|a\s+lot|much|little|plenty|value|skills|ideas|expertise|experience|resources|money|funding|perspective|insight|connections|baggage)\s+to\s+the\s+table|what\s+(?:[a-z]+\s+){0,2}(?:bring|brings|bringing|brought)\s+to\s+the\s+table)\b",
        "idiom",
        "«предложить, что он привнесёт»; не «принести к столу»."
    ),
    idiom!(
        "buck stops here",
        r"(?i)\bbuck\s+stops\s+(?:here|with)\b",
        "idiom",
        "Отвечаю лично я, дальше спихивать некому (девиз Трумэна)."
    ),
    idiom!(
        "bull in a china shop",
        r"(?i)\bbull\s+in\s+a\s+china\s+shop\b",
        "idiom",
        "Неуклюжий в хрупкой обстановке. «Как слон в посудной лавке». Не «бык в фарфоровом магазине»."
    ),
    idiom!(
        "burn bridges",
        r"(?i)\b(?:burn|burns|burned|burnt|burning)\s+(?:(?:one['’]s|his|her|their|my|your|our|all)\s+)?bridges\b",
        "idiom",
        "Идиома: «сжигать мосты / рвать все связи». Избегайте буквализма, если речь не о реальном мосте."
    ),
    idiom!(
        "burn the midnight oil",
        r"(?i)\b(?:burn|burns|burned|burnt|burning)\s+the\s+midnight\s+oil\b",
        "idiom",
        "Идиома: «засиживаться допоздна за работой / корпеть ночами». Не «жечь полуночное масло»."
    ),
    idiom!(
        "bury the lede",
        r"(?i)\bbur(?:y|ies|ied|ying)\s+the\s+(?:lede|lead)\b",
        "idiom",
        "«Спрятать главное в конце», «начать издалека». В журналистике не «похоронить лидера»."
    ),
    idiom!(
        "bus factor",
        r"(?i)\bbus\s+(?:factor|number)\b",
        "idiom",
        "Сколько ключевых людей можно потерять без краха проекта. «Bus-фактор» с пояснением, не «автобусный фактор»."
    ),
    idiom!(
        "buy the farm",
        r"(?i)\b(?:he|she|they|nearly|almost)\s+bought\s+the\s+farm\b",
        "idiom",
        "Военный сленг: погибнуть. Убедитесь, что это не покупка фермы."
    ),
    idiom!(
        "buy time",
        r"(?i)\b(?:buy|buys|buying|bought)\s+time\b",
        "idiom",
        "«выиграть/тянуть время»; не «купить время»."
    ),
    idiom!(
        "by hook or by crook",
        r"(?i)\bby\s+hook\s+or\s+by\s+crook\b",
        "idiom",
        "«правдами и неправдами / всеми способами»; не «крюком или крючком»."
    ),
    idiom!(
        "by the book",
        r"(?i)\bby\s+the\s+book\b",
        "idiom",
        "«строго по правилам / по инструкции»; не «по книге»."
    ),
    idiom!(
        "by the skin of one's teeth",
        r"(?i)\bby\s+the\s+skin\s+of\s+(?:my|your|his|her|our|their|one['’]s)\s+teeth\b",
        "idiom",
        "Удалось едва-едва — «чудом», «на волосок от провала». Не «кожей зубов»."
    ),
    idiom!(
        "call a spade a spade",
        r"(?i)\bcall(?:s|ing)?\s+a\s+spade\s+a\s+spade\b",
        "idiom",
        "«называть вещи своими именами»; не «называть лопату лопатой»."
    ),
    idiom!(
        "call in the cavalry",
        r"(?i)\b(?:call|calls|called|calling|send|sends|sent|sending)\s+in\s+the\s+cavalry\b",
        "idiom",
        "Если конницы нет, «вызвать подкрепление», «позвать на выручку». Не теряйте шутливый намёк на вестерн."
    ),
    idiom!(
        "call someone's bluff",
        r"(?i)\bcall(?:s|ed|ing)?\s+(?:my|your|his|her|our|their|(?:the\s+)?[a-z]+['’]s)\s+bluff\b",
        "idiom",
        "Заставить подтвердить угрозу делом — «взять на слабо», «проверить, не блефует ли». Не «назвать блеф»."
    ),
    idiom!(
        "call the shots",
        r"(?i)\bcall(?:s|ing)?\s+the\s+shots\b",
        "idiom",
        "«командовать / задавать тон / решать»; не «звать выстрелы»."
    ),
    idiom!(
        "can of worms",
        r"(?i)\bcan\s+of\s+worms\b",
        "idiom",
        "Куча проблем, которые лучше не трогать. «Осиное гнездо», «ящик Пандоры». Не «банка червей»."
    ),
    idiom!(
        "cat out of the bag",
        r"(?i)\b(?:let|lets|letting)\s+the\s+cat\s+out\s+of\s+the\s+bag\b",
        "idiom",
        "Выдать секрет, проговориться. «Шила в мешке не утаишь» — для the cat is out."
    ),
    idiom!(
        "caught red-handed",
        r"(?i)\b(?:catch|catches|caught|catching)\s+(?:(?:[a-z'’]+\s+){1,2})?red[-\s]+handed\b",
        "idiom",
        "Идиома: «поймать с поличным / застукать на месте преступления». Не «с красными руками»."
    ),
    idiom!(
        "change of heart",
        r"(?i)\bchange\s+of\s+heart\b",
        "idiom",
        "«перемена настроения / раздумал»; не «смена сердца»."
    ),
    idiom!(
        "chip on one's shoulder",
        r"(?i)\bchip\s+on\s+(?:one['’]s|his|her|their|my|your|our)\s+shoulder\b",
        "idiom",
        "Идиома: «затаённая обида / комплекс / вечно лезть на рожон». Не «щепка/чип на плече»."
    ),
    idiom!(
        "circle back",
        r"(?i)\bcircl(?:e|es|ed|ing)\s+back\b",
        "idiom",
        "На совещании — «вернёмся к этому позже», «я ещё свяжусь с вами». Не «опишем круг», если никто не меняет курс."
    ),
    idiom!(
        "clean slate",
        r"(?i)\b(?:a\s+)?clean\s+slate\b",
        "idiom",
        "«с чистого листа»; не «чистый сланец»."
    ),
    idiom!(
        "clear the air",
        r"(?i)\bclear(?:s|ed|ing)?\s+the\s+air\b",
        "idiom",
        "«разрядить обстановку / прояснить отношения»; не «очистить воздух»."
    ),
    idiom!(
        "close but no cigar",
        r"(?i)\bclose\s+but\s+no\s+cigar\b",
        "idiom",
        "«почти, но не считается / чуть-чуть не хватило»; не «близко, но без сигары»."
    ),
    idiom!(
        "close call",
        r"(?i)\bclose\s+(?:call|shave)s?\b",
        "idiom",
        "Идиома: «на волосок от беды / чуть не попался / еле пронесло». Не «близкий звонок/бритьё»."
    ),
    idiom!(
        "collateral damage",
        r"(?i)\bcollateral\s+damage\b",
        "idiom",
        "Военный эвфемизм «сопутствующий ущерб» может скрывать гибель мирных жителей. Не «залоговый ущерб»."
    ),
    idiom!(
        "come hell or high water",
        r"(?i)\bcome\s+hell\s+or\s+high\s+water\b",
        "idiom",
        "Во что бы то ни стало. «Хоть трава не расти», «любой ценой». Не «приди ад или высокая вода»."
    ),
    idiom!(
        "come out of the woodwork",
        r"(?i)\b(?:come|comes|came|coming)\s+out\s+of\s+the\s+woodwork\b",
        "idiom",
        "«повылезать из щелей / объявиться»; не «выйти из дерева»."
    ),
    idiom!(
        "come to a head",
        r"(?i)\b(?:come|comes|came|coming)\s+to\s+a\s+head\b",
        "idiom",
        "«назреть / достичь критической точки»; не «дойти до головы»."
    ),
    idiom!(
        "come to terms with",
        r"(?i)\b(?:come|comes|came|coming)\s+to\s+terms\s+with\b",
        "idiom",
        "«Смириться с потерей», «принять случившееся». В переговорах возможно «договориться». Не «прийти к терминам»."
    ),
    idiom!(
        "cook the books",
        r"(?i)\bcook(?:s|ed|ing)?\s+the\s+books\b",
        "idiom",
        "Подделывать отчётность. «Рисовать цифры», «крутить бухгалтерию». Не «готовить книги»."
    ),
    idiom!(
        "cost an arm and a leg",
        r"(?i)\b(?:cost|costs|costing|pay|pays|paid|paying)\s+an\s+arm\s+and\s+a\s+leg\b",
        "idiom",
        "Идиома: «влететь в копеечку / стоить целое состояние / бешеных денег». Не «стоить руку и ногу»."
    ),
    idiom!(
        "count one's chickens",
        r"(?i)\bcount(?:s|ing)?\s+(?:one['’]s|his|her|their|my|your)\s+chickens\b",
        "idiom",
        "«делить шкуру неубитого медведя»; не «считать цыплят»."
    ),
    idiom!(
        "cover all bases",
        r"(?i)\bcover(?:s|ed|ing)?\s+all\s+(?:the\s+)?bases\b",
        "idiom",
        "«подстраховаться / закрыть все вопросы»; не «покрыть все базы»."
    ),
    idiom!(
        "cover one's tracks",
        r"(?i)\bcover(?:s|ed|ing)?\s+(?:my|your|his|her|our|their|one['’]s)\s+tracks\b",
        "idiom",
        "Скрыть улики — «замести следы», «подчистить за собой». Не «прикрывать дорожки»."
    ),
    idiom!(
        "cross that bridge",
        r"(?i)\bcross(?:es|ed|ing)?\s+that\s+bridge\b",
        "idiom",
        "«решить проблему, когда до неё дойдёт»; не «перейти тот мост»."
    ),
    idiom!(
        "cry over spilled milk",
        r"(?i)\b(?:cry|cries|cried|crying)\s+over\s+spil(?:t|led)\s+milk\b",
        "idiom",
        "Идиома: «после драки кулаками махать / горевать о непоправимом». Не «плакать над пролитым молоком»."
    ),
    idiom!(
        "cry wolf",
        r"(?i)\b(?:cry|cries|cried|crying)\s+wolf\b",
        "idiom",
        "Поднимать ложную тревогу. «Кричать „волки“», «пугать понапрасну». Не «плакать о волке»."
    ),
    idiom!(
        "curveball",
        r"(?i)\b(?:throw|throws|threw|thrown|throwing)\s+(?:[a-z'’-]+\s+){0,2}a\s+curve[-\s]?ball\b",
        "idiom",
        "Подкинуть неожиданную задачу, «свинью подложить»."
    ),
    idiom!(
        "cut and run",
        r"(?i)\bcut(?:s|ting)?\s+and\s+run\b",
        "idiom",
        "Дать дёру, бросить всё и смыться."
    ),
    idiom!(
        "cut no ice",
        r"(?i)\b(?:cut|cuts|cutting)\s+no\s+ice\b",
        "idiom",
        "«Доводы на него не действуют», «такая отговорка не пройдёт». Не путайте с break the ice — «растопить лёд»."
    ),
    idiom!(
        "cut one's losses",
        r"(?i)\bcut(?:s|ting)?\s+(?:one['’]s|his|her|their|my|your)\s+losses\b",
        "idiom",
        "«вовремя остановиться / списать убытки»; не «резать потери»."
    ),
    idiom!(
        "cut someone some slack",
        r"(?i)\bcut(?:s|ting)?\s+(?:someone|somebody|him|her|them|me|us)\s+some\s+slack\b",
        "idiom",
        "«дать кому-то поблажку / не прижимать»; не «отрезать слабину»."
    ),
    idiom!(
        "cut the mustard",
        r"(?i)\b(?:cut|cuts|cutting)\s+the\s+mustard\b",
        "idiom",
        "Соответствовать, тянуть. «Не дотягивает», горчица ни при чём."
    ),
    idiom!(
        "danger close",
        r"(?i)\bdanger(?:[-‐‑–]|\s+)close\b",
        "idiom",
        "Команда предупреждает, что свои рядом с целью. «Осторожно, рядом свои!» Не «опасность близка»."
    ),
    idiom!(
        "dead cat bounce",
        r"(?i)\bdead\s+cat\s+bounce\b",
        "idiom",
        "Краткий отскок падающего рынка. «Отскок дохлой кошки» + пояснение «временный подъём перед падением»."
    ),
    idiom!(
        "dead drop",
        r"(?i)\bdead\s+drop(?:s|ped|ping)?\b",
        "idiom",
        "Тайник для бесконтактной передачи. «Тайник», «закладка». Не «мёртвая капля»."
    ),
    idiom!(
        "deep dive",
        r"(?i)\b(?:a\s+deep[-\s]dive|deep[-\s]dive\s+(?:into|on))\b",
        "idiom",
        "Подробный разбор, «копнуть глубже». Не «глубокое погружение» в деловом тексте."
    ),
    idiom!(
        "deep in the red",
        r"(?i)\b(?:(?:deep|deeper|still|already|back|remain|remains|remained|operating|running|ended\s+up|finish(?:ed)?|millions?|dollars?|pounds?|years?)\s+in\s+the\s+red|(?:slip|slipped|sliding|slide|fall|fell|fallen|plunge|plunged|go|went|gone)\s+into\s+the\s+red)\b",
        "idiom",
        "О финансах «в минусе», «в долгах». Не «в красном», если речь об убытках."
    ),
    idiom!(
        "different kettle of fish",
        r"(?i)\b(?:different|another|whole\s+other|fine|pretty)\s+kettle\s+of\s+fish\b",
        "idiom",
        "Совсем другое дело. «Другая опера», «это уже иное». Не «другой чайник рыбы»."
    ),
    idiom!(
        "dodge a bullet",
        r"(?i)\b(?:dodge|dodges|dodged|dodging)\s+a\s+bullet\b",
        "idiom",
        "Идиома: «пронесло / чудом избежать беды / выкрутиться». Не буквально «увернуться от пули» (вне боя)."
    ),
    idiom!(
        "dog and pony show",
        r"(?i)\bdog[-\s]and[-\s]pony\s+show\b",
        "idiom",
        "Отрепетированная показуха для начальства. «Цирк для гостей», «потёмкинская деревня». Не «шоу собак и пони»."
    ),
    idiom!(
        "dog whistle",
        r"(?i)\bdog[-\s]whistles?\b",
        "idiom",
        "Скрытый сигнал «своим» в политике. «Сигнал своим», «намёк для посвящённых». Не «собачий свисток»."
    ),
    idiom!(
        "dog-eat-dog",
        r"(?i)\bdog[- ]eat[- ]dog\b",
        "idiom",
        "«волчьи законы / каждый сам за себя»; не «собака ест собаку»."
    ),
    idiom!(
        "don't hold your breath",
        r"(?i)\b(?:don['’]t|do\s+not|wouldn['’]t)\s+hold\s+(?:your|my|his|her|their|our)\s+breath\b",
        "idiom",
        "Идиома: «не обольщайся / и не надейся / ждать придётся долго». Не «не задерживай дыхание»."
    ),
    idiom!(
        "don't look a gift horse in the mouth",
        r"(?i)\b(?:never|don['’]t|do\s+not)\s+look\s+a\s+gift\s+horse\s+in\s+the\s+mouth\b",
        "idiom",
        "«дарёному коню в зубы не смотрят»; не буквально."
    ),
    idiom!(
        "double down",
        r"(?i)\bdoubl(?:e|es|ed|ing)\s+down\b",
        "idiom",
        "Упорствовать ещё сильнее, повышать ставки. Не «удвоить вниз»."
    ),
    idiom!(
        "down to the wire",
        r"(?i)\bdown\s+to\s+the\s+wire\b",
        "idiom",
        "«до последнего момента / на финишной прямой»; не «вниз к проволоке»."
    ),
    idiom!(
        "draw a bead on",
        r"(?i)\b(?:draw|draws|drew|drawn|drawing)\s+a\s+bead\s+on\b",
        "idiom",
        "Стрелок «взял на мушку», «прицелился». В переносном смысле «наметил цель». Не «нарисовал бусину»."
    ),
    idiom!(
        "draw the line",
        r"(?i)\b(?:draw|draws|drawing|drew)\s+the\s+line\b",
        "idiom",
        "«провести черту / установить предел»; не «нарисовать линию»."
    ),
    idiom!(
        "drink the Kool-Aid",
        r"(?i)\b(?:drink|drinks|drank|drunk|drinking)\s+the\s+kool[-\s]*aid\b",
        "idiom",
        "Идиома: «слепо поверить пропаганде / подсесть на идеологию / зомбироваться». Не «пить газировку»."
    ),
    idiom!(
        "drive someone up the wall",
        r"(?i)\b(?:drive|drives|driving|drove)\s+(?:someone|somebody|him|her|them|me|us|one)\s+up\s+the\s+wall\b",
        "idiom",
        "«сводить с ума / доводить до бешенства»; не «вести к стене»."
    ),
    idiom!(
        "drop the ball",
        r"(?i)\b(?:drop|drops|dropped|dropping)\s+the\s+ball\b",
        "idiom",
        "Идиома: «облажаться / сплоховать / упустить дело». Не «уронить мяч»."
    ),
    idiom!(
        "ducks in a row",
        r"(?i)\bducks?\s+in\s+a\s+row\b",
        "idiom",
        "«всё разложено по полочкам / подготовиться»; не «утки в ряд»."
    ),
    idiom!(
        "duct-tape fix",
        r"(?i)\bduct[-\s]tape\s+(?:fix|solution|engineering|approach)s?\b",
        "idiom",
        "Костыль, слеплено на скорую руку. «На соплях и изоленте». Не буквально «ремонт скотчем»."
    ),
    idiom!(
        "ear to the ground",
        r"(?i)\bears?\s+to\s+the\s+ground\b",
        "idiom",
        "«держать ухо востро / чутко следить»; не «ухо к земле»."
    ),
    idiom!(
        "eat crow",
        r"(?i)\b(?:eat|eats|ate|eating|eaten)\s+crow\b",
        "idiom",
        "Признать ошибку с позором, «посыпать голову пеплом»."
    ),
    idiom!(
        "eat humble pie",
        r"(?i)\b(?:eat|eats|eating|ate|eaten)\s+humble\s+pie\b",
        "idiom",
        "«проглотить обиду / смириться и извиниться»; не «есть скромный пирог»."
    ),
    idiom!(
        "eat your own dog food",
        r"(?i)\b(?:eat(?:s|ing|en)?\s+(?:your|our|their|his|her)\s+own\s+dog\s?food|dogfooding)\b",
        "idiom",
        "Пользоваться собственным продуктом. «Сапожник с сапогами», «сами на себе». Не «есть собачью еду»."
    ),
    idiom!(
        "egg on one's face",
        r"(?i)\begg\s+on\s+(?:one['’]s|his|her|their|my|your)\s+face\b",
        "idiom",
        "«сесть в лужу / выставить себя посмешищем»; не «яйцо на лице»."
    ),
    idiom!(
        "eggs in one basket",
        r"(?i)\beggs\s+in\s+one\s+basket\b",
        "idiom",
        "Идиома: «ставить всё на одну карту / класть все яйца в одну корзину». Сохраняйте естественную идиому."
    ),
    idiom!(
        "face the music",
        r"(?i)\b(?:face|faces|faced|facing)\s+the\s+music\b",
        "idiom",
        "Идиома: «расхлёбывать кашу / держать ответ / принять последствия». Не «встретить музыку лицом»."
    ),
    idiom!(
        "fair and square",
        r"(?i)\bfair\s+and\s+square\b",
        "idiom",
        "«честно и открыто / по-честному»; не «честно и квадратно»."
    ),
    idiom!(
        "fall on one's sword",
        r"(?i)\b(?:fall|falls|falling|fell|fallen)\s+on\s+(?:my|your|his|her|its|our|their|one['’]s|someone['’]s)\s+(?:own\s+)?swords?\b",
        "idiom",
        "«Взять вину на себя», «подать в отставку». В политическом романе не спешите писать о самоубийстве."
    ),
    idiom!(
        "fall through the cracks",
        r"(?i)\b(?:fall|falls|falling|fell)\s+through\s+the\s+cracks\b",
        "idiom",
        "«выпасть из поля зрения / ускользнуть от внимания»; не «упасть в трещины»."
    ),
    idiom!(
        "false flag",
        r"(?i)\bfalse[-\s]flag(?:s)?\b",
        "idiom",
        "Операция под чужим знаменем, провокация. «Под чужим флагом». Не «ложный флаг»."
    ),
    idiom!(
        "feather in one's cap",
        r"(?i)\bfeather\s+in\s+(?:one['’]s|his|her|their|my|your|our)\s+cap\b",
        "idiom",
        "Идиома: «повод для гордости / козырь в копилку / личное достижение». Не «перо в кепке»."
    ),
    idiom!(
        "fight fire with fire",
        r"(?i)\b(?:fight|fights|fighting|fought)\s+fire\s+with\s+fire\b",
        "idiom",
        "«клин клином вышибать / отвечать тем же»; не «бороться с огнём огнём»."
    ),
    idiom!(
        "fight tooth and nail",
        r"(?i)\b(?:fight|fights|fighting|fought)\s+tooth\s+and\s+nail\b",
        "idiom",
        "«бороться не на жизнь, а на смерть / изо всех сил»; не «зубом и ногтем»."
    ),
    idiom!(
        "flash in the pan",
        r"(?i)\bflash\s+in\s+the\s+pan\b",
        "idiom",
        "«пустышка / мимолётный успех / пороху хватило ненадолго»; не «вспышка на сковороде»."
    ),
    idiom!(
        "fly by the seat of your pants",
        r"(?i)\b(?:by|from)\s+the\s+seat\s+of\s+(?:your|my|his|her|their)\s+pants\b",
        "idiom",
        "Действовать на глазок, по наитию. «На ощупь», «по наитию». Не «по сиденью штанов»."
    ),
    idiom!(
        "fly in the ointment",
        r"(?i)\bfly\s+in\s+the\s+ointment\b",
        "idiom",
        "«ложка дёгтя в бочке мёда»; не «муха в мази»."
    ),
    idiom!(
        "fly off the handle",
        r"(?i)\b(?:fly|flies|flew|flown|flying)\s+off\s+the\s+handle\b",
        "idiom",
        "Идиома: «выйти из себя / сорваться с катушек / взбелениться». Не «слететь с ручки»."
    ),
    idiom!(
        "fog of war",
        r"(?i)\bfog\s+of\s+war\b",
        "idiom",
        "Военн. (Клаузевиц): «туман войны / неразбериха боя». Сохраняйте термин, не «военный туман»."
    ),
    idiom!(
        "food for thought",
        r"(?i)\bfood\s+for\s+thought\b",
        "idiom",
        "«пища для размышлений»; не «еда для мысли»."
    ),
    idiom!(
        "friendly fire",
        r"(?i)\bfriendly(?:[-‐‑]|\s+)fire\b",
        "idiom",
        "«Огонь по своим», «накрыли свои». В сводке не «дружелюбный огонь». В сатире сохраните горькую иронию."
    ),
    idiom!(
        "gaslight",
        r"(?i)\bgaslight(?:s|ed|ing)?\b",
        "idiom",
        "Заставлять сомневаться в своей адекватности. «Газлайтинг», «морочить голову». Не «газовое освещение»."
    ),
    idiom!(
        "get away with murder",
        r"(?i)\b(?:get|gets|got|gotten|getting)\s+away\s+with\s+murder\b",
        "idiom",
        "О безнаказанности — «ему всё сходит с рук», «на него управы нет». В детективе проверьте, не было ли убийства."
    ),
    idiom!(
        "get buy-in",
        r"(?i)\b(?:get|gets|got|getting|gotten|gain|gains|gained|gaining|secure|secures|secured|securing)\s+(?:their\s+|team\s+|management\s+|stakeholder\s+|executive\s+|full\s+)?buy(?:[-‐‑]|\s+)in\b",
        "idiom",
        "В управлении — «заручиться поддержкой», «добиться согласия». Речь об одобрении идеи, не о покупке доли."
    ),
    idiom!(
        "get one's foot in the door",
        r"(?i)\b(?:get|gets|getting|got)\s+(?:one['’]s|his|her|their|my|your)\s+foot\s+in\s+the\s+door\b",
        "idiom",
        "«войти в доверие / зацепиться, пробить первый шанс»; не «всунуть ногу в дверь»."
    ),
    idiom!(
        "get the ball rolling",
        r"(?i)\b(?:get|gets|got|gotten|getting|set|sets|setting|start|starts|started|starting)\s+the\s+ball\s+rolling\b",
        "idiom",
        "Дать делу ход — «положить начало», «сдвинуть дело с мёртвой точки». На совещании не «покатить мяч»."
    ),
    idiom!(
        "get under someone's skin",
        r"(?i)\b(?:get|gets|got|gotten|getting)\s+under\s+(?:(?:my|your|his|her|its|our|their|one['’]s|someone['’]s)|[a-z]+['’]s)\s+skin\b",
        "idiom",
        "«Действовать на нервы» или «запасть в душу». Смотрите на чувства героя, не пишите «залезть под кожу» автоматически."
    ),
    idiom!(
        "get wind of",
        r"(?i)\b(?:get|gets|got|gotten|getting|catch|catches|caught|catching)\s+wind\s+of\b",
        "idiom",
        "«Пронюхать», «прослышать» о чём-то тайном. Не «поймать ветер», если речь о слухах."
    ),
    idiom!(
        "gild the lily",
        r"(?i)\bgild(?:s|ed|ing)?\s+the\s+lily\b",
        "idiom",
        "Украшать то, что и так хорошо; перестараться."
    ),
    idiom!(
        "give someone the benefit of the doubt",
        r"(?i)\b(?:give|gives|giving|gave|given)\s+(?:[a-z]+(?:['’][a-z]+)?\s+){1,3}the\s+benefit\s+of\s+the\s+doubt\b",
        "idiom",
        "«Поверить на слово», «истолковать сомнения в чью-то пользу». Не «дать преимущество сомнения»."
    ),
    idiom!(
        "go belly up",
        r"(?i)\b(?:go|goes|going|went|gone)\s+belly\s+up\b",
        "idiom",
        "«обанкротиться / пойти ко дну»; не «лечь животом вверх»."
    ),
    idiom!(
        "go dark",
        r"(?i)\b(?:go|goes|went|gone|going)\s+dark\b",
        "idiom",
        "У разведчиков «прекратить выходить на связь», о системе «отключиться». Не «стемнело», если исчез сигнал."
    ),
    idiom!(
        "go haywire",
        r"(?i)\b(?:go|goes|going|went|gone)\s+haywire\b",
        "idiom",
        "«сломаться / выйти из-под контроля»; не «пойти сеновалом»."
    ),
    idiom!(
        "go off the rails",
        r"(?i)\b(?:go|goes|going|went|gone)\s+off\s+the\s+rails\b",
        "idiom",
        "«сбиться с пути / сорваться»; не «сойти с рельсов» (калька)."
    ),
    idiom!(
        "go out on a limb",
        r"(?i)\b(?:go|goes|went|gone|going)\s+out\s+on\s+a\s+limb\b",
        "idiom",
        "Рискнуть репутацией или высказаться без поддержки — «рискну предположить», «пойду против всех». Не «выйти на ветку»."
    ),
    idiom!(
        "go the whole hog",
        r"(?i)\b(?:go|goes|going|went|gone)\s+the\s+whole\s+hog\b",
        "idiom",
        "«пойти ва-банк / оторваться по полной»; не «идти на всю свинью»."
    ),
    idiom!(
        "go through the motions",
        r"(?i)\b(?:go|goes|went|gone|going)\s+through\s+the\s+motions\b",
        "idiom",
        "«Делать для вида», «по инерции». Не «проходить через движения»."
    ),
    idiom!(
        "go to ground",
        r"(?i)\b(?:go|goes|went|gone|going)\s+to\s+ground\b",
        "idiom",
        "О беглеце — «залечь на дно», «затаиться». Под огнём — «залечь». Не «отправиться к земле»."
    ),
    idiom!(
        "go under the knife",
        r"(?i)\b(?:go|goes|going|went|gone)\s+under\s+the\s+knife\b",
        "idiom",
        "«лечь под нож / на операцию»; не «уйти под нож»."
    ),
    idiom!(
        "golden handcuffs",
        r"(?i)\bgolden\s+handcuffs\b",
        "idiom",
        "Деньги и бонусы, которые не дают уйти. «Золотые наручники», «держат деньгами». Не про наручники буквально."
    ),
    idiom!(
        "golden parachute",
        r"(?i)\bgolden\s+parachutes?\b",
        "idiom",
        "Щедрый выходной пакет топ-менеджеру. «Золотой парашют». Не спасательный парашют."
    ),
    idiom!(
        "grasp at straws",
        r"(?i)\bgrasp(?:s|ing|ed)?\s+at\s+straws\b",
        "idiom",
        "«хвататься за соломинку»; не «за травинки»."
    ),
    idiom!(
        "grass is always greener",
        r"(?i)\bgrass\s+is\s+(?:always\s+)?greener\b",
        "idiom",
        "Идиома: «хорошо там, где нас нет / у соседа трава зеленее». Избегайте буквального «трава всегда зеленее»."
    ),
    idiom!(
        "green with envy",
        r"(?i)\bgreen\s+with\s+envy\b",
        "idiom",
        "«позеленеть от зависти»; устоялось."
    ),
    idiom!(
        "Hail Mary",
        r"(?i)\bHail\s+Mary\s+(?:pass|play|move|shot|attempt)\b",
        "idiom",
        "Отчаянная попытка наудачу, «последний шанс». Без pass — возможно, молитва."
    ),
    idiom!(
        "hang in the balance",
        r"(?i)\b(?:hang|hangs|hung|hanging)\s+in\s+the\s+balance\b",
        "idiom",
        "Идиома: «висеть на волоске / судьба решается сейчас». Не «висеть в равновесии»."
    ),
    idiom!(
        "hang someone out to dry",
        r"(?i)\b(?:hang|hangs|hanging|hung)\s+(?:(?:[a-z]+(?:['’][a-z]+)?\s+){1,3})?out\s+to\s+dry\b",
        "idiom",
        "«Бросить на произвол судьбы», «оставить расхлёбывать в одиночку». Не «вывесить сушиться»."
    ),
    idiom!(
        "have an axe to grind",
        r"(?i)\b(?:have|has|had|having|got)\s+an\s+axe?\s+to\s+grind\b",
        "idiom",
        "Есть личный мотив — «преследует свой интерес», «у него свои счёты». Не «надо наточить топор»."
    ),
    idiom!(
        "hearts and minds",
        r"(?i)\b(?:(?:win|wins|winning|won|conquer|conquering|capture|capturing)\s+(?:the\s+)?hearts\s+and\s+minds|hearts\s+and\s+minds\s+(?:of|campaign|strategy|approach|battle))\b",
        "idiom",
        "«умы и сердца / завоевать доверие населения»; не «сердца и разумы»."
    ),
    idiom!(
        "herding cats",
        r"(?i)\b(?:herd(?:ing|s|ed)?\s+cats|like\s+herding\s+cats)\b",
        "idiom",
        "Пытаться организовать неуправляемых людей. «Пасти котов», «бесполезная затея». Не про реальных кошек."
    ),
    idiom!(
        "hit the ground running",
        r"(?i)\bhit(?:s|ting)?\s+the\s+ground\s+running\b",
        "idiom",
        "«С ходу взяться за дело», «сразу набрать темп». Не «удариться о землю на бегу»."
    ),
    idiom!(
        "hit the sack",
        r"(?i)\b(?:hit|hits|hitting)\s+the\s+(?:sack|hay)\b",
        "idiom",
        "Идиома: «завалиться спать / на боковую». Не «ударить мешок/сено»."
    ),
    idiom!(
        "hoist by own petard",
        r"(?i)\bhoist\s+(?:by|with|on)\s+(?:his|her|their|its|my|your)\s+own\s+petard\b",
        "idiom",
        "«Гамлет»: сам угодил в свою ловушку, «за что боролся, на то и напоролся»."
    ),
    idiom!(
        "hold the fort",
        r"(?i)\b(?:hold|holds|holding|held)\s+(?:down\s+)?the\s+fort\b",
        "idiom",
        "«Остаться за главного», «присмотреть за делами». В офисе не «удерживать форт»."
    ),
    idiom!(
        "hold the line",
        r"(?i)\b(?:hold|holds|held|holding)\s+the\s+line\b",
        "idiom",
        "В бою «держать оборону», в споре «не уступать», по телефону «не кладите трубку». Не везде «держать линию»."
    ),
    idiom!(
        "honeypot",
        r"(?i)\bhoney[-\s]?(?:pot|trap)s?\b",
        "idiom",
        "Ловушка на соблазн (шпионаж, ИТ). «Медовая ловушка», «приманка». Не «горшок мёда»."
    ),
    idiom!(
        "hurry up and wait",
        r"(?i)\bhurry\s+up\s+and\s+wait\b",
        "idiom",
        "Армейская суета ради долгого ожидания. «Беги быстрее — стой дольше». Не нейтральное «торопись и жди»."
    ),
    idiom!(
        "in the ballpark",
        r"(?i)\b(?:in\s+the\s+ballpark|ballpark\s+(?:figure|estimate|number))\b",
        "idiom",
        "Идиома: «примерная прикидка / ориентировочно / близко к истине». Не «на стадионе»."
    ),
    idiom!(
        "in the clear",
        r"(?i)\bin\s+the\s+clear\b",
        "idiom",
        "«Вне опасности», «с нас сняли подозрения». Не «на ясном месте». В радиосвязи возможно «открытым текстом»."
    ),
    idiom!(
        "in the loop",
        r"(?i)\b(?:keep|keeps|kept|keeping|stay)\s+(?:[a-z'’-]+\s+){0,2}in\s+the\s+loop\b",
        "idiom",
        "Держать в курсе. Не «в петле»."
    ),
    idiom!(
        "in the nick of time",
        r"(?i)\bin\s+the\s+nick\s+of\s+time\b",
        "idiom",
        "Идиома: «в самый последний момент / тютелька в тютельку / еле успеть». Не «в зарубке времени»."
    ),
    idiom!(
        "in the pipeline",
        r"(?i)\bin\s+the\s+pipeline\b",
        "idiom",
        "О проектах — «в разработке», о поставках — «на подходе». Не «в трубопроводе», если речь о планах компании."
    ),
    idiom!(
        "jump the shark",
        r"(?i)\b(?:jump|jumps|jumped|jumping)\s+the\s+shark\b",
        "idiom",
        "Идиома: «скатиться в абсурд / исписаться / перегнуть палку» (о сюжете, шоу). Не «перепрыгнуть акулу»."
    ),
    idiom!(
        "keep a straight face",
        r"(?i)\b(?:keep|keeps|keeping|kept)\s+a\s+straight\s+face\b",
        "idiom",
        "«Сохранить невозмутимый вид», «не рассмеяться». Не «держать лицо прямым»."
    ),
    idiom!(
        "keep at bay",
        r"(?i)\b(?:keep|keeps|kept|keeping|hold|holds|held|holding)\s+(?:[a-z'’]+\s+){1,3}at\s+bay\b",
        "idiom",
        "Идиома: «сдерживать / держать на расстоянии / не подпускать». Не «держать в бухте»."
    ),
    idiom!(
        "keep someone in the loop",
        r"(?i)\b(?:keep|keeps|keeping|kept)\s+(?:(?:[a-z]+(?:['’][a-z]+)?\s+){1,3})?in\s+the\s+loop\b",
        "idiom",
        "«Держать в курсе», «сообщать новости». Не «держать в петле»."
    ),
    idiom!(
        "keep tabs on",
        r"(?i)\b(?:keep|keeps|kept|keeping)\s+tabs\s+on\b",
        "idiom",
        "«Следить за кем-то», «держать на примете». В триллере это может быть слежка, не «вкладки» браузера."
    ),
    idiom!(
        "keeping up with the Joneses",
        r"(?i)\b(?:keep|keeps|kept|keeping)\s+up\s+with\s+the\s+joneses\b",
        "idiom",
        "Не отставать от соседей в потреблении. «Не хуже людей», «гонка за соседями». Не «успевать за Джонсами»."
    ),
    idiom!(
        "kick the bucket",
        r"(?i)\b(?:kick|kicks|kicked|kicking)\s+the\s+bucket\b",
        "idiom",
        "Сыграть в ящик, отбросить коньки: грубовато-шутливо о смерти."
    ),
    idiom!(
        "kick the can down the road",
        r"(?i)\bkick(?:s|ed|ing)?\s+the\s+can\s+(?:further\s+|farther\s+)?down\s+the\s+road\b",
        "idiom",
        "Откладывать неприятное решение — «тянуть время», «оставить проблему преемникам». Не «пинать банку по дороге»."
    ),
    idiom!(
        "last straw",
        r"(?i)\b(?:last|final)\s+straw\b",
        "idiom",
        "Идиома: «последняя капля (переполнившая чашу)». Не «последняя соломинка» (если нет верблюда)."
    ),
    idiom!(
        "last-ditch effort",
        r"(?i)\blast(?:[-‐‑–]|\s+)ditch\s+(?:efforts?|attempts?|stands?|bid)\b",
        "idiom",
        "«Последняя отчаянная попытка». Не «усилия в последней канаве»."
    ),
    idiom!(
        "leave money on the table",
        r"(?i)\b(?:leave|leaves|leaving|left)\s+money\s+on\s+the\s+table\b",
        "idiom",
        "«Упустить выгоду», «продешевить». На переговорах не «оставить деньги на столе»."
    ),
    idiom!(
        "let sleeping dogs lie",
        r"(?i)\blet\s+sleeping\s+dogs\s+lie\b",
        "idiom",
        "Не трогай старую проблему. «Не буди лихо, пока оно тихо». Не «пусть спящие собаки лежат»."
    ),
    idiom!(
        "lipstick on a pig",
        r"(?i)\blipstick\s+on\s+a\s+pig\b",
        "idiom",
        "Глянец поверх убогой сути. «Хоть в шёлк одень», «навести лоск». Не «помада на свинье» без пояснения."
    ),
    idiom!(
        "lock and load",
        r"(?i)\b(?:lock\s+and\s+load|locked\s+and\s+loaded|lock\s+['’]n['’]\s+load)\b",
        "idiom",
        "Команда «К бою!», о состоянии «во всеоружии». Не «запереть и загрузить». В переносном смысле «полная готовность»."
    ),
    idiom!(
        "lowball",
        r"(?i)\blow[-\s]?ball(?:s|ed|ing)?\b",
        "idiom",
        "Занизить оценку или предложение, чтобы продавить. «Дать смешную цену». Не «низкий мяч»."
    ),
    idiom!(
        "make a dent in",
        r"(?i)\b(?:make|makes|made|making)\s+(?:a|any|no|a\s+real|a\s+big)\s+dent\s+in\b",
        "idiom",
        "«Сдвинуть дело с места», «заметно сократить долг». Не «оставить вмятину» в бюджете."
    ),
    idiom!(
        "make ends meet",
        r"(?i)\b(?:make|makes|made|making)\s+ends\s+meet\b",
        "idiom",
        "Идиома: «сводить концы с концами». Не «заставлять концы встречаться»."
    ),
    idiom!(
        "mission creep",
        r"(?i)\bmission\s+creep\b",
        "idiom",
        "Задача незаметно разрастается. «Расползание мандата», «втянулись глубже». Не «ползучесть миссии»."
    ),
    idiom!(
        "more than one can chew",
        r"(?i)\b(?:bite|bites|bit|bitten|biting)\s+off\s+more\s+than\b",
        "idiom",
        "Взвалить на себя непосильное, «не по зубам»."
    ),
    idiom!(
        "move the needle",
        r"(?i)\b(?:move|moves|moved|moving)\s+the\s+needle\b",
        "idiom",
        "Корп. сленг: «сдвинуть дело с мёртвой точки / заметно повлиять на результат». Не «двигать иголку»."
    ),
    idiom!(
        "nail on the head",
        r"(?i)\b(?:hit|hits|hitting)\s+the\s+nail\s+(?:right\s+)?on\s+the\s+head\b",
        "idiom",
        "Попасть в точку, «не в бровь, а в глаз»."
    ),
    idiom!(
        "need-to-know basis",
        r"(?i)\bneed(?:[-‐‑]|\s+)to(?:[-‐‑]|\s+)know\s+basis\b",
        "idiom",
        "Сведения дают лишь тем, кому они нужны по работе. «Только по служебной необходимости», не «на основе нужды знать»."
    ),
    idiom!(
        "no bandwidth",
        r"(?i)\b(?:mental|emotional|cognitive|no|enough|my|your|his|her)\s+bandwidth\b",
        "idiom",
        "О человеке: нет сил, времени, внимания. «Не вывожу», «голова занята». Не «пропускная способность»."
    ),
    idiom!(
        "no joy",
        r"(?i)\bno\s+joy\b",
        "idiom",
        "По рации «цель не вижу», «безрезультатно». В донесении не «никакой радости»."
    ),
    idiom!(
        "no-brainer",
        r"(?i)\bno[-\s]+brainers?\b",
        "idiom",
        "Идиома: «элементарное решение / и думать нечего / очевидный выбор». Не «безмозглый»."
    ),
    idiom!(
        "not hold one's breath",
        r"(?i)\b(?:do\s+not|don['’]t|would\s+not|wouldn['’]t|will\s+not|won['’]t|shouldn['’]t|not)\s+(?:be\s+holding|hold)\s+(?:my|your|his|her|our|their|one['’]s)\s+breath\b",
        "idiom",
        "Скептическое «я бы особо не надеялся», «не жди скорого ответа». В диалоге это редко совет о дыхании."
    ),
    idiom!(
        "off the hook",
        r"(?i)\boff\s+the\s+hook\b",
        "idiom",
        "Идиома: «выкрутиться / выйти сухим из воды» или «снята трубка» (телефон). Не «слезть с крюка»."
    ),
    idiom!(
        "off the record",
        r"(?i)\boff\s+the\s+record\b",
        "idiom",
        "Идиома: «не для печати / не под запись / между нами». Не «вне записи/рекорда»."
    ),
    idiom!(
        "on borrowed time",
        r"(?i)\bon\s+borrowed\s+time\b",
        "idiom",
        "«Жить в долг у судьбы», «дни сочтены». Не «на одолженном времени»."
    ),
    idiom!(
        "on my six",
        r"(?i)\b(?:on|watch|got|check)\s+(?:my|your|our|his|her)\s+six\b",
        "idiom",
        "Военный жаргон: «сзади», «прикрой тыл» (часовой циферблат). Не «на моих шести»."
    ),
    idiom!(
        "on the back burner",
        r"(?i)\bon\s+(?:the|a)\s+back(?:[-‐‑–]|\s+)burner\b",
        "idiom",
        "«Отложить в долгий ящик», «отодвинуть на второй план». Не «на задней горелке» вне кухни."
    ),
    idiom!(
        "on the fence",
        r"(?i)\b(?:sit|sits|sat|sitting|be|is|are|was|were|still)\s+on\s+the\s+fence\b",
        "idiom",
        "Идиома: «колебаться / сидеть на двух стульях / не определиться». Не «сидеть на заборе»."
    ),
    idiom!(
        "one-trick pony",
        r"(?i)\bone[-\s]trick\s+pon(?:y|ies)\b",
        "idiom",
        "Умеет только одно. «Одна струна», «на один номер». Не «пони с одним трюком»."
    ),
    idiom!(
        "operating in the red",
        r"(?i)\b(?:(?:operat(?:e|es|ed|ing)|remain(?:s|ed|ing)?|stay(?:s|ed|ing)?|end(?:s|ed|ing)?\s+(?:up|the\s+year)|firmly|back|still|we['’]re|(?:accounts?|compan(?:y|ies)|business|bank|firm|budget|balance|club)\s+(?:is|was|are|were|remains?))\s+(?:deep\s+|deeply\s+)?in\s+the\s+red|in\s+the\s+red\s+by\s+(?:over\s+|almost\s+|nearly\s+)?(?:[$£€]?\d+|millions|thousands))\b",
        "idiom",
        "О счетах или компании — «в минусе», «работать в убыток». Не «в красном», если речь о балансе."
    ),
    idiom!(
        "out of left field",
        r"(?i)\bout\s+of\s+left(?:[-‐‑–]|\s+)field\b",
        "idiom",
        "«Как снег на голову», «совсем неожиданно». Вне бейсбола не «с левого поля»."
    ),
    idiom!(
        "out of one's depth",
        r"(?i)\bout\s+of\s+(?:my|your|his|her|its|our|their|one['’]s|someone['’]s)\s+depth\b",
        "idiom",
        "«Не по зубам», «я в этом не разбираюсь». Не «за пределами глубины» вне воды."
    ),
    idiom!(
        "out of the blue",
        r"(?i)\bout\s+of\s+the\s+blue\b",
        "idiom",
        "Идиома: «как гром среди ясного неба / ни с того ни с сего / вдруг». Не «из синего»."
    ),
    idiom!(
        "pass the buck",
        r"(?i)\b(?:pass|passes|passed|passing)\s+the\s+buck\b",
        "idiom",
        "Идиома: «перевести стрелки / свалить ответственность на другого». Не «передать доллар»."
    ),
    idiom!(
        "pay through the nose",
        r"(?i)\b(?:pay|pays|paid|paying)\s+through\s+the\s+nose\b",
        "idiom",
        "Идиома: «платить втридорога / разориться». Не «платить через нос»."
    ),
    idiom!(
        "perfect storm",
        r"(?i)\bperfect\s+storm\b",
        "idiom",
        "«идеальный шторм — стечение худших обстоятельств»; не «совершенный шторм»."
    ),
    idiom!(
        "phone it in",
        r"(?i)\b(?:phon(?:e|es|ed|ing))\s+it\s+in\b",
        "idiom",
        "Работать спустя рукава, «на отвяжись»."
    ),
    idiom!(
        "pink slip",
        r"(?i)\bpink\s+slips?\b",
        "idiom",
        "Уведомление об увольнении. «Получить расчёт», «вылететь». Не «розовая квитанция»."
    ),
    idiom!(
        "plausible deniability",
        r"(?i)\bplausible\s+deniability\b",
        "idiom",
        "Возможность правдоподобно всё отрицать. «Отрицаемость», «чтоб не подкопались». Не дословная калька."
    ),
    idiom!(
        "play hardball",
        r"(?i)\bplay(?:s|ed|ing)?\s+hardball\b",
        "idiom",
        "Жёстко давить, играть без церемоний. «Играть жёстко», «по-взрослому». Не «играть в жёсткий мяч»."
    ),
    idiom!(
        "play it by ear",
        r"(?i)\b(?:play|plays|played|playing)\s+it\s+by\s+ear\b",
        "idiom",
        "Идиома: «действовать по обстановке / импровизировать / там посмотрим». Не «играть на слух»."
    ),
    idiom!(
        "plead the Fifth",
        r"(?i)\b(?:plead|pleads|pleaded|pled|take|takes|took|invok(?:e|es|ed))\s+the\s+Fifth\b",
        "idiom",
        "5-я поправка США: не свидетельствовать против себя. «Воспользоваться правом молчать»."
    ),
    idiom!(
        "poison pill",
        r"(?i)\bpoison[-\s]pill\b",
        "idiom",
        "«Отравленная пилюля»: защита от поглощения или гибельная оговорка в сделке."
    ),
    idiom!(
        "pot calling the kettle black",
        r"(?i)\bpot\s+calling\s+the\s+kettle\s+black\b",
        "idiom",
        "Упрёк в собственном грехе. «Чья бы корова мычала», «сам такой». Не «горшок зовёт чайник чёрным»."
    ),
    idiom!(
        "pull rank",
        r"(?i)\bpull(?:s|ed|ing)?\s+rank\b",
        "idiom",
        "Воспользоваться старшинством — «надавить авторитетом», «напомнить, кто здесь главный». Не просьба повысить в звании."
    ),
    idiom!(
        "pull someone's leg",
        r"(?i)\b(?:pull|pulls|pulled|pulling)\s+(?:my|your|his|her|their|our|[a-z]+['’]s)\s+leg\b",
        "idiom",
        "Идиома: «разыгрывать / морочить голову / вешать лапшу». Не «тянуть за ногу»."
    ),
    idiom!(
        "pull strings",
        r"(?i)\b(?:pull|pulls|pulled|pulling)\s+(?:(?:a\s+few|some|the)\s+)?strings\b",
        "idiom",
        "Нажать на связи, подсуетиться; the strings — дёргать за ниточки."
    ),
    idiom!(
        "pull the plug",
        r"(?i)\b(?:pull|pulls|pulled|pulling)\s+the\s+plug\b",
        "idiom",
        "Идиома: «прикрыть лавочку / свернуть проект / отключить от аппаратов». Не «выдернуть пробку»."
    ),
    idiom!(
        "pull the rug out",
        r"(?i)\b(?:pull|pulls|pulled|pulling)\s+the\s+rug\s+out\b",
        "idiom",
        "Лишить поддержки в один момент. «Выбить почву из-под ног». Не «выдернуть коврик»."
    ),
    idiom!(
        "push the envelope",
        r"(?i)\bpush(?:es|ed|ing)?\s+the\s+envelope\b",
        "idiom",
        "Раздвигать границы возможного (жаргон лётчиков). Не «толкать конверт»."
    ),
    idiom!(
        "radio silence",
        r"(?i)\bradio\s+silence\b",
        "idiom",
        "Радиомолчание; переносно — ни слуху ни духу."
    ),
    idiom!(
        "rain check",
        r"(?i)\brain[-\s]?check\b",
        "idiom",
        "«Давай в другой раз»: отказ с обещанием перенести."
    ),
    idiom!(
        "rat race",
        r"(?i)\brat\s+race\b",
        "idiom",
        "Изматывающая гонка за деньгами и статусом. «Бег в колесе». Не «крысиные бега»."
    ),
    idiom!(
        "read the room",
        r"(?i)\bread(?:s|ing)?\s+the\s+room\b",
        "idiom",
        "«Уловить настроение собравшихся». В упрёке «Ты хоть видишь, что у людей на лицах?» Не «читать комнату»."
    ),
    idiom!(
        "reinvent the wheel",
        r"(?i)\breinvent(?:s|ed|ing)?\s+the\s+wheel\b",
        "idiom",
        "Заново делать уже готовое. «Изобретать велосипед». Не «изобретать колесо»."
    ),
    idiom!(
        "rub someone the wrong way",
        r"(?i)\brub(?:s|bed|bing)?\s+(?:[a-z]+(?:['’][a-z]+)?\s+){1,3}(?:up\s+)?the\s+wrong\s+way\b",
        "idiom",
        "«Раздражать», «действовать на нервы». Не «тереть в неправильную сторону»."
    ),
    idiom!(
        "rubber stamp",
        r"(?i)\brubber[-\s]stamp(?:s|ed|ing)?\b",
        "idiom",
        "Штамповать не глядя; rubber-stamp body — карманный орган."
    ),
    idiom!(
        "rules of engagement",
        r"(?i)\brules\s+of\s+engagement\b",
        "idiom",
        "В бою «правила применения силы», в споре «правила игры». Не «правила помолвки»."
    ),
    idiom!(
        "run of the mill",
        r"(?i)\brun[-\s]+of[-\s]+the[-\s]+mill\b",
        "idiom",
        "Идиома: «заурядный / рядовой / ширпотребный». Не «бег мельницы»."
    ),
    idiom!(
        "run on fumes",
        r"(?i)\b(?:run|runs|ran|running)\s+on\s+fumes\b",
        "idiom",
        "Держаться на последних силах. «На последних парах», «на честном слове». Не «ехать на выхлопе»."
    ),
    idiom!(
        "run the numbers",
        r"(?i)\b(?:run|runs|ran|running)\s+the\s+numbers\b",
        "idiom",
        "«Прикинуть, что выйдет», «сделать расчёты». Не «прогнать номера»."
    ),
    idiom!(
        "run up the flagpole",
        r"(?i)\b(?:run|runs|ran|running)\s+(?:[a-z]+(?:['’][a-z]+)?\s+){0,3}up\s+the\s+flagpole\b",
        "idiom",
        "О новой идее — «прощупать почву», «посмотреть, как отреагируют». На планёрке не «поднять на флагшток»."
    ),
    idiom!(
        "sacred cow",
        r"(?i)\bsacred\s+cows?\b",
        "idiom",
        "Идиома: «священная корова / неприкосновенная догма». В деловой речи часто лучше «неприкасаемый принцип»."
    ),
    idiom!(
        "save face",
        r"(?i)\b(?:save|saves|saved|saving|lose|loses|lost|losing)\s+face\b",
        "idiom",
        "Идиома: «сохранить / потерять лицо / не ударить в грязь лицом». Не «спасти лицо»."
    ),
    idiom!(
        "scope creep",
        r"(?i)\bscope\s+creep\b",
        "idiom",
        "ТЗ расползается, задачи множатся на ходу. «Расползание объёма работ». Не «ползучесть масштаба»."
    ),
    idiom!(
        "scorched earth policy",
        r"(?i)\bscorched[- ]earth\s+(?:policy|tactics)\b",
        "idiom",
        "«тактика выжженной земли»; устоялось, не «политика сожжённой земли»."
    ),
    idiom!(
        "screw the pooch",
        r"(?i)\bscrew(?:s|ed|ing)?\s+the\s+pooch\b",
        "idiom",
        "Жаргон астронавтов и военных: «крупно облажаться». Грубо; не про собаку."
    ),
    idiom!(
        "see eye to eye",
        r"(?i)\b(?:see|sees|saw|seen|seeing)\s+eye\s+to\s+eye\b",
        "idiom",
        "Идиома: «сходиться во взглядах / находить общий язык». Не «смотреть глаза в глаза»."
    ),
    idiom!(
        "sell down the river",
        r"(?i)\b(?:sell|sells|sold|selling)\s+(?:[a-z'’-]+\s+){1,2}down\s+the\s+river\b",
        "idiom",
        "Предать, продать с потрохами. Происхождение связано с работорговлей."
    ),
    idiom!(
        "shock and awe",
        r"(?i)\bshock\s+and\s+awe\b",
        "idiom",
        "«шок и трепет / демонстрация силы»; не «удар и благоговение»."
    ),
    idiom!(
        "shoot from the hip",
        r"(?i)\b(?:shoot|shoots|shot|shooting)\s+from\s+the\s+hip\b",
        "idiom",
        "Говорить и делать без подготовки, напрямик. «С плеча», «не подумав». Не «стрелять от бедра» в переносном."
    ),
    idiom!(
        "shoot oneself in the foot",
        r"(?i)\b(?:shoot|shoots|shot|shooting)\s+(?:myself|yourself|himself|herself|themselves|ourselves|oneself)\s+in\s+the\s+foot\b",
        "idiom",
        "Идиома: «выстрелить себе в ногу / самому себе навредить / подрубить сук, на котором сидишь»."
    ),
    idiom!(
        "sitting duck",
        r"(?i)\bsitting\s+ducks?\b",
        "idiom",
        "«Лёгкая мишень», «беззащитная цель». Не «сидячая утка»."
    ),
    idiom!(
        "skeleton in the closet",
        r"(?i)\bskeletons?\s+in\s+the\s+(?:closet|cupboard)\b",
        "idiom",
        "Постыдная семейная тайна. «Скелет в шкафу» — образ уже свой. Не «скелет в чулане» буквально."
    ),
    idiom!(
        "skin in the game",
        r"(?i)\bskin\s+in\s+the\s+game\b",
        "idiom",
        "Идиома (Талеб/бизнес): «личная заинтересованность / рисковать собственной шкурой». Не «кожа в игре»."
    ),
    idiom!(
        "skin of one's teeth",
        r"(?i)\bby\s+the\s+skin\s+of\s+(?:my|his|her|their|our|your)\s+teeth\b",
        "idiom",
        "Едва-едва, чудом, на волосок. Не «кожей зубов»."
    ),
    idiom!(
        "slam dunk",
        r"(?i)\bslam[-\s]dunk\b",
        "idiom",
        "Верняк, дело в шляпе. Баскетбольный бросок — только на площадке."
    ),
    idiom!(
        "sleep with the fishes",
        r"(?i)\b(?:sleep|sleeps|sleeping|swims?)\s+with\s+the\s+fishes\b",
        "idiom",
        "Мафиозное: труп на дне. «Кормит рыб»."
    ),
    idiom!(
        "SNAFU / FUBAR",
        r"(?i)\b(?:snafu|fubar|tarfu)s?\b",
        "idiom",
        "Армейское «полный бардак / всё угроблено». «Куча мала», «полный завал». Не оставлять латиницу без пояснения."
    ),
    idiom!(
        "sour grapes",
        r"(?i)\bsour\s+grapes\b",
        "idiom",
        "Обесценить недоступное. «Зелен виноград» (Крылов), «не очень-то и хотелось». Не «кислый виноград»."
    ),
    idiom!(
        "stacked deck",
        r"(?i)\b(?:stack(?:ed|s|ing)?\s+the\s+deck|deck\s+(?:is|was)\s+stacked)\b",
        "idiom",
        "Условия изначально нечестные. «Краплёная колода», «всё решено заранее». Не «сложенная колода»."
    ),
    idiom!(
        "stand down",
        r"(?i)\b(?:stand|stands|stood|standing)\s+down\b",
        "idiom",
        "Команда «Отбой!», «Прекратить операцию!» О должностном лице «уйти в отставку». Не «встать внизу»."
    ),
    idiom!(
        "steal someone's thunder",
        r"(?i)\b(?:steal|steals|stole|stolen|stealing)\s+(?:my|your|his|her|their|our|[a-z]+['’]s)\s+thunder\b",
        "idiom",
        "Идиома: «перетянуть одеяло на себя / перехватить инициативу / затмить». Не «украсть гром»."
    ),
    idiom!(
        "step up to the plate",
        r"(?i)\bstep(?:s|ped|ping)?\s+up\s+to\s+the\s+plate\b",
        "idiom",
        "Взять ответственность на себя, не подвести. Бейсбол не переносить."
    ),
    idiom!(
        "stick to one's guns",
        r"(?i)\b(?:stick|sticks|stuck|sticking)\s+to\s+(?:one['’]s|his|her|their|my|your|our)\s+guns\b",
        "idiom",
        "Идиома: «стоять на своём / не отступать от принципов». Не «держаться за пушки»."
    ),
    idiom!(
        "straight from the horse's mouth",
        r"(?i)\bstraight\s+from\s+the\s+horse['’]s\s+mouth\b",
        "idiom",
        "Из первых уст, из надёжного источника. «Из первых рук». Не «прямо из лошадиного рта»."
    ),
    idiom!(
        "straw man",
        r"(?i)\bstraw[-\s]?man\s+(?:argument|fallacy|version)?\b",
        "idiom",
        "Соломенное чучело: подмена тезиса оппонента. В праве и бизнесе — подставное лицо."
    ),
    idiom!(
        "sweep under the rug",
        r"(?i)\b(?:sweep|sweeps|swept|sweeping)\s+(?:[a-z]+\s+){0,3}under\s+the\s+(?:rug|carpet|mat)\b",
        "idiom",
        "Замять, спрятать проблему. «Замять под сукно», «спрятать под ковёр». Не «подмести под коврик»."
    ),
    idiom!(
        "tail wagging the dog",
        r"(?i)\btail\s+wagging\s+the\s+dog\b",
        "idiom",
        "Мелочь управляет главным. «Хвост виляет собакой» — образ сохранить, смысл пояснить. Не «хвост собаки»."
    ),
    idiom!(
        "take a rain check",
        r"(?i)\b(?:take|takes|took|taken|taking)\s+a\s+rain\s+check\b",
        "idiom",
        "Идиома: «перенести на другой раз / в следующий раз обязательно». Не «взять дождевой чек»."
    ),
    idiom!(
        "take it offline",
        r"(?i)\btake\s+(?:it|this|that|the\s+conversation)\s+offline\b",
        "idiom",
        "Обсудить вне встречи, лично. «Обсудим отдельно», «в личке». Не «уйти в офлайн»."
    ),
    idiom!(
        "take point",
        r"(?i)\b(?:take|takes|taking|took|taken)\s+point\b",
        "idiom",
        "«Идти первым», «возглавить операцию». Не «взять точку», если назначают ведущего."
    ),
    idiom!(
        "take point on",
        r"(?i)\b(?:(?:took|taken|taking|takes)\s+point|(?:i['’]ll|you|she['’]ll|he['’]ll|let\s+me|let\s+him|let\s+her|who\s+will|who\s+should)\s+take\s+point|take\s+point\s+(?:on|for|while|until|and|this|tonight|today))\b",
        "idiom",
        "В дозоре «идти первым», в рабочей группе «взять дело на себя». Не путайте с захватом опорного пункта."
    ),
    idiom!(
        "take the fall",
        r"(?i)\b(?:take|takes|took|taken|taking)\s+the\s+fall\b",
        "idiom",
        "«Взять вину на себя», «оказаться крайним». Уточните, добровольно ли герой расплачивается за других. Не «принять падение»."
    ),
    idiom!(
        "the other shoe drops",
        r"(?i)\b(?:the\s+)?other\s+shoe\s+(?:to\s+drop|drop(?:s|ped|ping)?|(?:has|had)\s+dropped)\b",
        "idiom",
        "«Ждать, когда грянет гром», «готовиться ко второму удару». Первое событие предвещает следующее. Не тащите в сцену туфлю."
    ),
    idiom!(
        "third rail",
        r"(?i)\bthird\s+rail\b",
        "idiom",
        "Тема, трогать которую политически смертельно. «Смертельная тема», «табу». Не «третий рельс» без пояснения."
    ),
    idiom!(
        "three sheets to the wind",
        r"(?i)\bthree\s+sheets\s+to\s+the\s+wind\b",
        "idiom",
        "В стельку пьян (морской образ). «Накидался», «под мухой». Не «три листа по ветру»."
    ),
    idiom!(
        "throw for a loop",
        r"(?i)\b(?:throw|throws|threw|thrown|throwing|knock(?:s|ed|ing)?)\s+(?:[a-z'’-]+\s+){1,2}for\s+a\s+loop\b",
        "idiom",
        "Ошарашить, выбить из колеи."
    ),
    idiom!(
        "throw good money after bad",
        r"(?i)\b(?:throw|throws|threw|thrown|throwing)\s+good\s+money\s+after\s+bad\b",
        "idiom",
        "Пытаться спасти уже потерянные деньги новыми тратами — «и дальше вбухивать деньги впустую». Не про качество купюр."
    ),
    idiom!(
        "throw shade",
        r"(?i)\b(?:throw|throws|threw|thrown|throwing)\s+shade\b",
        "idiom",
        "Ядовито принижать, колоть исподтишка. «Проехаться», «шпилька». Не «бросать тень»."
    ),
    idiom!(
        "tip your hand",
        r"(?i)\btip(?:s|ped|ping)?\s+(?:your|his|her|their|our)\s+hand\b",
        "idiom",
        "Раскрыть намерения раньше времени. «Выдать карты», «проговориться». Не «наклонить руку»."
    ),
    idiom!(
        "toe the line",
        r"(?i)\btoe(?:s|d|ing)?\s+the\s+line\b",
        "idiom",
        "«Подчиниться правилам», «держаться линии партии». Не «идти на цыпочках» и не «тянуть линию»."
    ),
    idiom!(
        "top brass",
        r"(?i)\btop\s+brass\b",
        "idiom",
        "Высшее командование, начальство. «Большие шишки», «генералитет». Не «верхняя латунь»."
    ),
    idiom!(
        "touch base",
        r"(?i)\btouch(?:es|ed|ing)?\s+base\b",
        "idiom",
        "О коротком разговоре по работе — «созвониться», «обсудить, как идут дела». Не «прикоснуться к базе»."
    ),
    idiom!(
        "trim the fat",
        r"(?i)\btrim(?:s|med|ming)?\s+the\s+fat\b",
        "idiom",
        "В бюджете «урезать лишние расходы», в тексте «убрать всё лишнее». Не «срезать жир» вне кухни."
    ),
    idiom!(
        "twist someone's arm",
        r"(?i)\btwist(?:s|ed|ing)?\s+(?:my|your|his|her|our|their|[a-z]+['’]s)\s+arms?\b",
        "idiom",
        "«Выкручивать руки», «дожать». В шутливом ответе «Ну ладно, уговорил!» Не всегда речь о физическом насилии."
    ),
    idiom!(
        "up in the air",
        r"(?i)\b(?:still|is|are|remains?|left|everything)\s+up\s+in\s+the\s+air\b",
        "idiom",
        "Ещё не решено, «вилами на воде писано». Не «в воздухе»."
    ),
    idiom!(
        "watch your six",
        r"(?i)\b(?:watch|watches|watched|watching|cover|covers|covered|covering|check|checks|checked|checking)\s+(?:my|your|his|her|our|their)\s+(?:six|6)\b",
        "idiom",
        "Watch your six — «смотри, что сзади», cover my six — «прикрой меня». Шесть часов здесь направление за спиной, не время."
    ),
    idiom!(
        "water under the bridge",
        r"(?i)\bwater\s+under\s+the\s+bridge\b",
        "idiom",
        "Дело прошлое, обиды забыты. «Много воды утекло», «быльём поросло». Не «вода под мостом»."
    ),
    idiom!(
        "we're in the clear",
        r"(?i)\b(?:(?:am|is|are|was|were|be|been|you['’]re|he['’]s|she['’]s|we['’]re|they['’]re|i['’]m|all|finally|now|back|still|already|completely|safely|transmit|transmitted|sent|broadcast)\s+in\s+the\s+clear|clear\s+of\s+suspicion)\b",
        "idiom",
        "«Опасность миновала», «подозрения сняты». В радиопереговорах бывает «открытым текстом», не «ясно и чётко»."
    ),
    idiom!(
        "wet work",
        r"(?i)\bwet\s?(?:work|job)s?\b",
        "idiom",
        "Заказные убийства. «Мокрое дело», «зачистка». Не «влажная работа»."
    ),
    idiom!(
        "when pigs fly",
        r"(?i)\bwhen\s+pigs\s+fly\b",
        "idiom",
        "Никогда. «Когда рак на горе свистнет». Не «когда свиньи полетят»."
    ),
    idiom!(
        "window dressing",
        r"(?i)\bwindow[-\s]dressing\b",
        "idiom",
        "Показное благополучие, украшение отчётности. «Для витрины», «показуха». Не «оформление витрин»."
    ),
    idiom!(
        "writing on the wall",
        r"(?i)\bwriting\s+(?:is\s+)?on\s+the\s+wall\b",
        "idiom",
        "Идиома (библ.): «грозное предзнаменование / конец уже предрешён / всё ясно без слов». Не «надпись на стене»."
    ),
    idiom!(
        "yak shaving",
        r"(?i)\byak[-\s]shaving\b",
        "idiom",
        "Бесконечная подготовка вместо дела. «Брить яка» + пояснение, «возня ради возни». Не про яка буквально."
    ),
    // --- false_friend ---
    idiom!(
        "academic question",
        r"(?i)\b(?:purely|merely|now)\s+(?:an\s+)?academic\b",
        "false_friend",
        "Чисто теоретический, уже не важный. Не «академический»."
    ),
    idiom!(
        "academic record",
        r"(?i)\bacademic\s+(?:records?|performance|achievements?|credentials|background|qualifications?)\b",
        "false_friend",
        "Об учёбе — «успеваемость», о квалификации — «образование». Не «академическая запись»."
    ),
    idiom!(
        "accurate data",
        r"(?i)\baccurate\s+(?:data|measurements?|readings?|figures?|description|account|estimate|picture|representation|assessment)\b",
        "false_friend",
        "Ложный друг: «точные (достоверные) данные/оценка». Не «аккуратные»!"
    ),
    idiom!(
        "actionable intelligence",
        r"(?i)\bactionable\s+intelligence\b",
        "false_friend",
        "«оперативно значимые разведданные»; не «подлежащая иску интеллигенция»."
    ),
    idiom!(
        "actual cost",
        r"(?i)\b(?:actual|the\s+actual)\s+(?:cost|number|figure|size|reason|truth|facts?|location|words|value)s?\b",
        "false_friend",
        "«Реальный, фактический». Не «актуальный, важный сейчас»."
    ),
    idiom!(
        "actual reason",
        r"(?i)\b(?:the|an?|in)\s+actual\s+(?:fact|reason|cause|number|cost|words?)\b",
        "false_friend",
        "Actual — настоящий, фактический. «Актуальный» — current, topical."
    ),
    idiom!(
        "actually (context)",
        r"(?i)\bactually\s+(?:happened|meant|said|was|is|were|are|did|does|know|think|believe|worked|existed)\b",
        "false_friend",
        "Ложный друг: «на самом деле / фактически / вообще-то». Не «актуально»!"
    ),
    idiom!(
        "alien species",
        r"(?i)\balien\s+(?:species|life(?:[-‐‑]|\s+)?forms?|races?|civili[zs]ations?|organisms?|technolog(?:y|ies))\b",
        "false_friend",
        "В космосе «внеземной вид», в экологии «чужеродный вид». Не всякий чужеродный организм прилетел с другой планеты."
    ),
    idiom!(
        "ammunition magazine",
        r"(?i)\b(?:ammunition|ammo|rifle|pistol|gun|empty|fresh|spare|full|extended|powder)\s+magazines?\b",
        "false_friend",
        "Ложный друг: «магазин (оружия) / боеукладка / пороховой погреб». Не «журнал»!"
    ),
    idiom!(
        "anxious to please",
        r"(?i)\banxious\s+to\s+please\b",
        "false_friend",
        "«изо всех сил старающийся угодить»; не «тревожный, чтобы угодить»."
    ),
    idiom!(
        "apparent contradiction",
        r"(?i)\bapparent\s+contradiction\b",
        "false_friend",
        "«кажущееся/внешнее противоречие»; не «очевидное» (apparent = кажущийся)."
    ),
    idiom!(
        "application form",
        r"(?i)\b(?:application\s+forms?|(?:job|visa|loan|grant|college|patent)\s+applications?)\b",
        "false_friend",
        "Для визы или работы «анкета», для займа «заявка». Не «форма приложения» и не «аппликация»."
    ),
    idiom!(
        "argue convincingly",
        r"(?i)\bargue(?:s|d|ing)?\s+convincingly\b",
        "false_friend",
        "«убедительно доказывать/утверждать»; не «убедительно спорить»."
    ),
    idiom!(
        "arresting image",
        r"(?i)\barresting\s+image\b",
        "false_friend",
        "«захватывающий/запоминающийся образ»; не «арестовывающее изображение»."
    ),
    idiom!(
        "artist (collocations)",
        r"(?i)\b(?:con|makeup|escape|tattoo|visual|recording|starving|martial|scam|street|digital)\s+artists?\b",
        "false_friend",
        "Ложный друг: «художник / мастер / аферист (con artist) / визажист». Не «артист»!"
    ),
    idiom!(
        "assume responsibility",
        r"(?i)\bassume(?:s|d|ing)?\s+responsibility\b",
        "false_friend",
        "«взять на себя ответственность»; не «предположить ответственность»."
    ),
    idiom!(
        "attending/ship's physician",
        r"(?i)\b(?:attending|family|primary\s+care|emergency|ship['’]s|personal|chief|court)\s+physicians?\b",
        "false_friend",
        "Ложный друг: «врач / доктор / терапевт». Никогда не «физик» (физик — physicist)!"
    ),
    idiom!(
        "authoritative source",
        r"(?i)\bauthoritative\s+source\b",
        "false_friend",
        "«компетентный/официальный источник»; не «властный источник»."
    ),
    idiom!(
        "awfully good",
        r"(?i)\bawfully\s+(?:good|nice|kind|sorry|glad|clever|quiet)\b",
        "false_friend",
        "Усилитель: «ужасно мило» = очень мило. Не «отвратительно»."
    ),
    idiom!(
        "band of brothers",
        r"(?i)\bband\s+of\s+(?:brothers|soldiers|rebels|warriors|outlaws|mercenaries|survivors|thieves|raiders|pilgrims)\b",
        "false_friend",
        "«Отряд, ватага, братство». Не «полоса братьев» и не музыкальная группа."
    ),
    idiom!(
        "band of rebels",
        r"(?i)\bbands?\s+of\s+(?:rebels|outlaws|thieves|robbers|mercenaries|soldiers|refugees|survivors|travell?ers|adventurers|pilgrims|warriors)\b",
        "false_friend",
        "О людях — «отряд», «группа». «Шайка» годится для разбойников, не для любой группы путников или беженцев."
    ),
    idiom!(
        "banner year",
        r"(?i)\bbanner\s+year\b",
        "false_friend",
        "«рекордный/удачный год»; не «знамённый год»."
    ),
    idiom!(
        "battery of tests",
        r"(?i)\bbattery\s+of\s+(?:tests|questions|assessments)\b",
        "false_friend",
        "«серия/комплекс тестов»; не «батарейка тестов»."
    ),
    idiom!(
        "billion years",
        r"(?i)\bbillions?\s+(?:of\s+)?(?:years|dollars|people|stars|miles)\b",
        "false_friend",
        "Billion — миллиард, не «биллион»."
    ),
    idiom!(
        "blank round",
        r"(?i)\bblank\s+(?:rounds?|cartridges?|ammunition)\b",
        "false_friend",
        "«Холостой патрон». Не «пустой раунд» и не «пустая гильза»."
    ),
    idiom!(
        "blanket ban",
        r"(?i)\bblanket\s+(?:ban|prohibition|coverage)\b",
        "false_friend",
        "«полный/тотальный запрет (охват)»; не «одеяльный»."
    ),
    idiom!(
        "bleak/real prospect",
        r"(?i)\b(?:bleak|daunting|exciting|real|grim|terrifying|bright|little|no)\s+prospects?\b",
        "false_friend",
        "Ложный друг: «перспектива / вероятность / вид на будущее». Не «проспект (улица)»!"
    ),
    idiom!(
        "board of directors",
        r"(?i)\bboard\s+of\s+directors\b",
        "false_friend",
        "«совет директоров»; не «доска директоров»."
    ),
    idiom!(
        "body of evidence",
        r"(?i)\bbody\s+of\s+evidence\b",
        "false_friend",
        "«совокупность доказательств/данных»; не «тело доказательств»."
    ),
    idiom!(
        "body of work",
        r"(?i)\bbody\s+of\s+work\b",
        "false_friend",
        "«корпус работ / творческое наследие»; не «тело работы»."
    ),
    idiom!(
        "bond yield",
        r"(?i)\b(?:(?:bond|treasury)\s+yields?|yields?\s+on\s+(?:government\s+|treasury\s+)?bonds)\b",
        "false_friend",
        "«Доходность облигации». Не «урожай» и не обязательно купонная ставка."
    ),
    idiom!(
        "brilliant light",
        r"(?i)\bbrilliant\s+(?:lights?|flash(?:es)?|glow|white|blue|red|green|yellow|sunshine|sunlight|beams?)\b",
        "false_friend",
        "О свете «ослепительный», о цвете «яркий», «насыщенный». Не «гениальный» и не «бриллиантовый»."
    ),
    idiom!(
        "bring charges",
        r"(?i)\b(?:bring|brings|brought|press(?:es|ed|ing)?|drop(?:s|ped|ping)?)\s+(?:the\s+|all\s+)?charges\b",
        "false_friend",
        "Предъявить или снять обвинения. Не «заряды» и не «плата»."
    ),
    idiom!(
        "bus / copper conductor",
        r"(?i)\b(?:bus|train|orchestra|choir|copper|electrical|good|poor)\s+conductors?\b",
        "false_friend",
        "Брит. bus conductor — контролёр; orchestra — дирижёр; copper — проводник. Не «кондуктор» по умолчанию."
    ),
    idiom!(
        "business end",
        r"(?i)\bbusiness\s+end\b",
        "false_friend",
        "«Рабочая часть, дуло, жало». Не «бизнес-конец»."
    ),
    idiom!(
        "by design / grand design",
        r"(?i)\b(?:by\s+design|(?:grand|flawed|intelligent|poor|structural|hull)\s+design)\b",
        "false_friend",
        "Многозначное: «намеренно / по замыслу / конструкция / проект». Не везде «дизайн»!"
    ),
    idiom!(
        "capital offense",
        r"(?i)\bcapital\s+(?:offense|offence|crime|punishment)\b",
        "false_friend",
        "«преступление, караемое смертной казнью»; не «столичное преступление»."
    ),
    idiom!(
        "carbon monoxide",
        r"(?i)\bcarbon\s+monoxide\b",
        "false_friend",
        "«Угарный газ», в научной речи «монооксид углерода» (CO). Не путайте с углекислым газом (CO₂)."
    ),
    idiom!(
        "career diplomat",
        r"(?i)\bcareer\s+diplomat\b",
        "false_friend",
        "«кадровый дипломат»; не «карьерный дипломат»."
    ),
    idiom!(
        "case history",
        r"(?i)\b(?:medical|case|family|patient)\s+histor(?:y|ies)\b",
        "false_friend",
        "«Анамнез, история болезни». Не «медицинская летопись»."
    ),
    idiom!(
        "casual acquaintance",
        r"(?i)\bcasual\s+acquaintance\b",
        "false_friend",
        "«шапочное знакомство / случайный знакомый»; не «повседневный»."
    ),
    idiom!(
        "casualties",
        r"(?i)\b(?:heavy|civilian|military|no|mass|light)\s+casualties\b",
        "false_friend",
        "Потери: убитые И раненые, пострадавшие. Не «случайности» и не только «погибшие»."
    ),
    idiom!(
        "casualty (losses)",
        r"(?i)\b(?:heavy|light|civilian|military|war|first|mass|battlefield|suffered|inflicted)\s+casualt(?:y|ies)\b",
        "false_friend",
        "Ложный друг: «потери (убитые и раненые) / жертвы». Не «случайность» и не только «убитые»!"
    ),
    idiom!(
        "casualty department",
        r"(?i)\bcasualty\s+(?:department|ward|unit)\b",
        "false_friend",
        "В британской больнице «отделение неотложной помощи», «приёмное отделение». Не «отдел жертв»."
    ),
    idiom!(
        "catholic tastes",
        r"(?i)\bcatholic\s+tastes\b",
        "false_friend",
        "«разносторонние, широкие вкусы»; не «католические вкусы»."
    ),
    idiom!(
        "chamber (tech/anatomy)",
        r"(?i)\b(?:combustion|vacuum|echo|gas|torture|decompression|pressure|airlock|upper|lower|firing|stasis)\s+chambers?\b",
        "false_friend",
        "Многозначное: «камера (сгорания/пыток) / палата (парламента) / патронник». Не всегда «комната»."
    ),
    idiom!(
        "chamber of commerce",
        r"(?i)\bchambers?\s+of\s+commerce\b",
        "false_friend",
        "«Торговая палата». Не «камера коммерции»."
    ),
    idiom!(
        "chambered round",
        r"(?i)\b(?:chamber(?:s|ed|ing)?\s+(?:a\s+)?round|round\s+in\s+the\s+chamber|chambered)\b",
        "false_friend",
        "«Патрон в патроннике», «дослать патрон». Не «камерный выстрел»."
    ),
    idiom!(
        "character (story/moral)",
        r"(?i)\b(?:main|minor|supporting|fictional|shady|out\s+of|in|good|moral)\s+characters?\b",
        "false_friend",
        "Многозначное: «персонаж / тип / нрав / репутация» (out of character — «на него не похоже»). Не всегда «характер»!"
    ),
    idiom!(
        "character actor",
        r"(?i)\b(?:character\s+actors?|(?:he|she|it)['’]s\s+(?:a|quite\s+a)\s+character)\b",
        "false_friend",
        "character actor — характерный актёр; «he's a character» — чудак. Не «персонаж» буквально."
    ),
    idiom!(
        "charge (explosive/command)",
        r"(?i)\b(?:depth|explosive|shaped|demolition|breaching|electric|positive|negative|cavalry)\s+charges?\b",
        "false_friend",
        "Многозначное: «заряд (глубинный/кумулятивный/электрический) / атака». Не «плата» и не «обвинение»!"
    ),
    idiom!(
        "charged with murder",
        r"(?i)\bcharg(?:e|es|ed|ing)\s+(?:(?:him|her|them|me|us|you|the\s+suspect)\s+)?with\s+(?:murder|theft|fraud|treason|assault|manslaughter|arson|espionage|robbery)\b",
        "false_friend",
        "«Ему предъявили обвинение в убийстве», «её обвинили в краже». Не «признали виновным» — до приговора может быть далеко."
    ),
    idiom!(
        "checkered past",
        r"(?i)\bcheck(?:er)?ed\s+past\b",
        "false_friend",
        "«тёмное/неоднозначное прошлое»; не «клетчатое прошлое»."
    ),
    idiom!(
        "chemical plant",
        r"(?i)\bchemical\s+plant\b",
        "false_friend",
        "«химический завод»; не «химическое растение»."
    ),
    idiom!(
        "class action lawsuit",
        r"(?i)\bclass[- ]action\s+(?:lawsuit|suit|case)\b",
        "false_friend",
        "«коллективный/групповой иск»; не «классовый иск»."
    ),
    idiom!(
        "classified/marriage material",
        r"(?i)\b(?:raw|classified|reading|source|marriage|husband|wife|leadership|fissile|radioactive)\s+materials?\b",
        "false_friend",
        "Многозначное: «сырьё / секретные документы / подходящая партия (marriage ~)». Уходите от кальки «материал»."
    ),
    idiom!(
        "clinical detachment",
        r"(?i)\bclinical\s+(?:detachment|precision|coldness|tone)\b",
        "false_friend",
        "Холодная, бесстрастная отстранённость, точность. Не «клинический»."
    ),
    idiom!(
        "comedy routine",
        r"(?i)\b(?:comedy|dance|stand[-\s]?up|gym)\s+routine\b",
        "false_friend",
        "Номер, программа выступления; не «рутина»."
    ),
    idiom!(
        "commission a report",
        r"(?i)\bcommission(?:s|ed|ing)?\s+(?:a\s+|the\s+)?(?:report|study|inquiry|survey)\b",
        "false_friend",
        "«заказать/поручить исследование»; не «комиссия доклада»."
    ),
    idiom!(
        "compelling argument",
        r"(?i)\b(?:compelling|convincing|strong|weak|circular|legal)\s+arguments?\b",
        "false_friend",
        "«Довод, аргумент». Не «ссора, скандал»."
    ),
    idiom!(
        "compound a felony",
        r"(?i)\bcompound(?:s|ed|ing)?\s+(?:a\s+)?felony\b",
        "false_friend",
        "«замять/утаить преступление (за вознаграждение)»; не «составное преступление»."
    ),
    idiom!(
        "compound interest",
        r"(?i)\bcompound\s+interest\b",
        "false_friend",
        "«сложный процент»; не «составной интерес»."
    ),
    idiom!(
        "comprehensive guide/study",
        r"(?i)\bcomprehensive\s+(?:guide|plan|review|study|report|coverage|list|analysis|overview|survey|approach)\b",
        "false_friend",
        "Ложный друг: «исчерпывающий / всесторонний / комплексный». Не «понятный»!"
    ),
    idiom!(
        "comprehensive school",
        r"(?i)\bcomprehensive\s+school\b",
        "false_friend",
        "Британская общеобразовательная школа без отбора. Не «комплексная»."
    ),
    idiom!(
        "compromise security",
        r"(?i)\b(?:compromise|compromises|compromised|compromising)\s+(?:security|integrity|position|system|mission|operation|immune|safety|data|cover)\b",
        "false_friend",
        "Ложный друг: «поставить под угрозу / нарушить целостность / раскрыть (агента)». Не «пойти на компромисс»!"
    ),
    idiom!(
        "compromised agent",
        r"(?i)\b(?:compromised\s+(?:agents?|operatives?|informants?)|(?:agent|operative|informant)\s+(?:was|is|has\s+been|had\s+been)\s+compromised)\b",
        "false_friend",
        "Шпион «раскрыт», «провалился» или «перевербован» по сюжету. Не «агент, пошедший на компромисс»."
    ),
    idiom!(
        "concrete bunker",
        r"(?i)\bconcrete\s+(?:floor|bunker|slab|wall|pillbox|barrier|pier)s?\b",
        "false_friend",
        "«Бетонный». Не «конкретный»."
    ),
    idiom!(
        "concrete evidence/plan",
        r"(?i)\bconcrete\s+(?:evidence|proof|plans?|proposals?|examples?|steps?|actions?|results?|data)\b",
        "false_friend",
        "Многозначное: «весомые / неопровержимые / конкретные (улики, шаги)». Не «бетонные»!"
    ),
    idiom!(
        "conduct unbecoming",
        r"(?i)\bconduct\s+unbecoming\b",
        "false_friend",
        "«поведение, не подобающее званию/должности»; не «проводить неподобающе»."
    ),
    idiom!(
        "confidence trick",
        r"(?i)\bconfidence\s+(?:trick|trickster|man)\b",
        "false_friend",
        "«мошеннический трюк / афера доверия»; не «уверенный трюк»."
    ),
    idiom!(
        "conservative estimate",
        r"(?i)\bconservative\s+estimate\b",
        "false_friend",
        "«осторожная/заниженная оценка»; не «консервативная оценка»."
    ),
    idiom!(
        "consistent with",
        r"(?i)\bconsistent\s+(?:with|results?|pattern|behavior|behaviour|story|account|effort|performance)\b",
        "false_friend",
        "Ложный друг: «согласующийся с / стабильный / последовательный». Не «консистентный»!"
    ),
    idiom!(
        "control panel",
        r"(?i)\bcontrol\s+(?:panels?|rooms?|towers?|levers?|sticks?|surfaces?)\b",
        "false_friend",
        "В кабине «пульт управления», у пилота «ручка управления», в аэропорту «диспетчерская вышка». Не везде «контроль»."
    ),
    idiom!(
        "controlling interest",
        r"(?i)\bcontrolling\s+interest\b",
        "false_friend",
        "«контрольный пакет акций»; не «контролирующий интерес»."
    ),
    idiom!(
        "conventional weapons",
        r"(?i)\bconventional\s+(?:weapons?|arms|forces|warfare|warheads?|munitions|explosives?)\b",
        "false_friend",
        "В военном контексте «обычное вооружение», «неядерная боеголовка». Не «условное оружие»."
    ),
    idiom!(
        "correctional facility",
        r"(?i)\bcorrectional\s+facility\b",
        "false_friend",
        "«исправительное учреждение, тюрьма»; не «исправительное удобство»."
    ),
    idiom!(
        "cover is compromised",
        r"(?i)\b(?:(?:cover|identity|mission|operation|security|position|safe\s+house|network|communications)\s+(?:is|are|was|were|has\s+been|have\s+been|had\s+been|may\s+be|could\s+be)\s+compromised|compromis(?:e|es|ed|ing)\s+(?:the|our|their|his|her|my|your)\s+(?:cover|mission|operation|security|position|identity))\b",
        "false_friend",
        "Об агенте «его раскрыли», о задании «операция под угрозой». Compromise security — «поставить под угрозу», не «пойти на уступки»."
    ),
    idiom!(
        "cover letter",
        r"(?i)\bcover\s+letter\b",
        "false_friend",
        "«сопроводительное письмо»; не «письмо-обложка»."
    ),
    idiom!(
        "craft (vehicle)",
        r"(?i)\b(?:landing|space|air|water|small|enemy|alien|scout|assault|patrol|stealth|orbital)\s+craft\b",
        "false_friend",
        "Многозначное: «летательный аппарат / катер / судно» (мн. ч. тоже craft). Не «крафт» и не «ремесло»!"
    ),
    idiom!(
        "craft a plan",
        r"(?i)\bcraft(?:s|ed|ing)?\s+(?:a|the|their|his|her|our)\s+(?:plan|strategy|proposal)\b",
        "false_friend",
        "«Продумать план», «разработать стратегию». Не «скрафтить» вне игровой речи."
    ),
    idiom!(
        "credit (merit/film)",
        r"(?i)\b(?:take|give|deserve|claim|extra|tax|opening|closing|end)\s+credits?\b",
        "false_friend",
        "Многозначное: «заслуга / отдать должное / титры / налоговый вычет». Не «банковский кредит»!"
    ),
    idiom!(
        "critical condition/mass",
        r"(?i)\bcritical\s+(?:mass|condition|acclaim|moment|failure|hit|path|error|mission|role|juncture)\b",
        "false_friend",
        "Многозначное: «решающий / жизненно важный / тяжёлое состояние / восторг критиков». Не «критикующий»!"
    ),
    idiom!(
        "curious coincidence",
        r"(?i)\bcurious\s+(?:choice|coincidence|smell|sensation|fact|business|creature)s?\b",
        "false_friend",
        "«Странный, занятный». Не «любопытный человек»."
    ),
    idiom!(
        "current affairs",
        r"(?i)\bcurrent\s+affairs\b",
        "false_friend",
        "«текущие события / актуальная повестка»; не «текущие дела»."
    ),
    idiom!(
        "cut a figure",
        r"(?i)\b(?:cut|cuts|cutting)\s+(?:a|an)\s+(?:[a-z'’-]+\s+){0,1}figure\b",
        "false_friend",
        "Производить впечатление, выглядеть (жалко, эффектно). Не «вырезать фигуру»."
    ),
    idiom!(
        "cut a striking figure",
        r"(?i)\bcut(?:s|ting)?\s+(?:a|an)\s+(?:striking|fine|dashing|imposing|impressive|lonely|forlorn|sorry|ridiculous|pathetic|distinguished|majestic|elegant)\s+figure\b",
        "false_friend",
        "О впечатлении от человека — «выглядел внушительно», с sorry «представлял жалкое зрелище». Не «вырезал фигуру»."
    ),
    idiom!(
        "dance routine",
        r"(?i)\b(?:dance|ballet)\s+routines?\b",
        "false_friend",
        "«Танцевальный номер», «связка движений». Не «танцевальная рутина»."
    ),
    idiom!(
        "decade (time)",
        r"(?i)\b(?:a|one|two|three|four|five|several|few|last|next|past|first|half\s+a|over\s+a)\s+decades?\b",
        "false_friend",
        "Ложный друг: «десятилетие / десять лет». Не «декада» (в русском декада — 10 дней)!"
    ),
    idiom!(
        "decades",
        r"(?i)\b(?:for|over|past|last|next|few|several|two|three|four|many)\s+decades?\b",
        "false_friend",
        "«Десятилетия». Не «декады» (десять дней)."
    ),
    idiom!(
        "decorated officer",
        r"(?i)\b(?:(?:highly|much)\s+decorated|decorated\s+(?:officer|veteran|soldier|hero))\b",
        "false_friend",
        "Удостоенный наград, орденоносец; не «украшенный»."
    ),
    idiom!(
        "dedicated line",
        r"(?i)\bdedicated\s+(?:line|server|connection|channel)\b",
        "false_friend",
        "«выделенная линия/сервер»; не «преданная линия»."
    ),
    idiom!(
        "defer to",
        r"(?i)\bdefer(?:s|red|ring)?\s+to\s+(?:the\s+|his\s+|her\s+|their\s+|my\s+|your\s+|our\s+)?(?:judg(?:e)?ment|opinion|wishes|wisdom|authority|expertise|views?|decision|advice|will|leadership|someone|somebody|him|her|them|me|us|you|experts?|elders?|boss|committee|board|majority)\b",
        "false_friend",
        "«считаться с, уступать (мнению)»; не «откладывать до»."
    ),
    idiom!(
        "delicate balance",
        r"(?i)\bdelicate\s+(?:balance|negotiations|situation|matters?|questions?|issues?|operations?|instruments?|machinery)\b",
        "false_friend",
        "Равновесие «хрупкое», вопрос «щекотливый», прибор «чувствительный». Не подставляйте везде «деликатный»."
    ),
    idiom!(
        "disabuse of",
        r"(?i)\bdisabuse(?:s|d|ing)?\s+(?:[a-z]+\s+)?of\b",
        "false_friend",
        "«разубедить, вывести из заблуждения»; не «лишить злоупотребления»."
    ),
    idiom!(
        "discriminating taste",
        r"(?i)\bdiscriminating\s+(?:taste|palate|eye)\b",
        "false_friend",
        "«взыскательный/изысканный вкус»; не «дискриминирующий»."
    ),
    idiom!(
        "disinterested observer",
        r"(?i)\bdisinterested\s+(?:observer|party|scholar|arbiter)\b",
        "false_friend",
        "«беспристрастный наблюдатель»; не «незаинтересованный»."
    ),
    idiom!(
        "dramatic scenery",
        r"(?i)\bdramatic\s+(?:scenery|landscapes?|vistas?|views?|coastline)\b",
        "false_friend",
        "«Впечатляющий пейзаж», «захватывающий вид». Не «драматические декорации» в путевых заметках."
    ),
    idiom!(
        "dramatic shift/drop",
        r"(?i)\bdramatic\s+(?:increase|drop|fall|rise|shift|change|effect|difference|improvement|decline|reduction)\b",
        "false_friend",
        "Ложный друг: «резкий / стремительный / разительный / колоссальный». Не «драматический»!"
    ),
    idiom!(
        "due diligence",
        r"(?i)\bdue\s+diligence\b",
        "false_friend",
        "«должная проверка / осмотрительность»; не «должная старательность»."
    ),
    idiom!(
        "electrical/thermal conductor",
        r"(?i)\b(?:electrical|electric|thermal|heat|good|poor|super|semi)[-\s]+conductors?\b",
        "false_friend",
        "Ложный друг: «проводник (тока/тепла)». Не «кондуктор» и не «дирижёр»!"
    ),
    idiom!(
        "elementary school",
        r"(?i)\belementary\s+school\b",
        "false_friend",
        "«начальная школа»; не «элементарная школа»."
    ),
    idiom!(
        "eminent domain",
        r"(?i)\beminent\s+domain\b",
        "false_friend",
        "«право принудительного отчуждения (США)»; не «выдающийся домен»."
    ),
    idiom!(
        "empirical/raw data",
        r"(?i)\b(?:raw|empirical|hard|clinical|personal|corrupted|sensor|telemetry|classified|historical)\s+data\b",
        "false_friend",
        "Ложный друг: «данные / сведения» (в русском мн. ч.). Никогда не «дата»!"
    ),
    idiom!(
        "enormity of the crime",
        r"(?i)\benormity\s+of\s+(?:the\s+)?(?:crime|offence|offense|act)\b",
        "false_friend",
        "«чудовищность преступления»; не «огромность преступления»."
    ),
    idiom!(
        "entertain a thought",
        r"(?i)\bentertain(?:s|ed|ing)?\s+(?:a\s+|the\s+)?(?:thought|idea|notion|possibility)\b",
        "false_friend",
        "«допустить/рассмотреть мысль»; не «развлекать мысль»."
    ),
    idiom!(
        "epoxy/pine resin",
        r"(?i)\b(?:epoxy|synthetic|pine|tree|amber|cast|liquid|cured|sticky)\s+resins?\b",
        "false_friend",
        "Ложный друг: «смола (древесная/эпоксидная)». Никогда не «резина» (резина — rubber)!"
    ),
    idiom!(
        "eventual outcome",
        r"(?i)\beventual\s+(?:outcome|result|success|failure)\b",
        "false_friend",
        "«конечный/итоговый результат»; не «возможный»."
    ),
    idiom!(
        "eventually (verb)",
        r"(?i)\beventually\s+(?:realized|found|became|led|ended|died|agreed|turned|came|reached|managed|succeeded|failed)\b",
        "false_friend",
        "Ложный друг: «в конце концов / со временем / в итоге». Не «эвентуально» и не «возможно»!"
    ),
    idiom!(
        "exact/scale replica",
        r"(?i)\b(?:exact|scale|working|faithful|life[-\s]+size|full[-\s]+size|functional)\s+replicas?\b",
        "false_friend",
        "Ложный друг: «точная копия / макет / модель». Не «реплика (высказывание)»!"
    ),
    idiom!(
        "exacting standards",
        r"(?i)\bexacting\s+(?:standards|requirements|demands)\b",
        "false_friend",
        "«строгие/высокие требования»; не «точные стандарты»."
    ),
    idiom!(
        "explosive yield",
        r"(?i)\b(?:(?:explosive|nuclear|blast)\s+yields?|yield\s+of\s+(?:the\s+|a\s+)?(?:bomb|warhead|explosion|device)|yield\s+of\s+\d+(?:[.,]\d+)?\s+(?:kilo|mega)tons?)\b",
        "false_friend",
        "О взрыве — «мощность», часто в тротиловом эквиваленте. Не «урожайность» и не масса самой бомбы."
    ),
    idiom!(
        "fabric of reality",
        r"(?i)\bfabric\s+of\s+(?:space|spacetime|reality|society|time|the\s+universe|life|civilization)\b",
        "false_friend",
        "Ложный друг: «ткань пространства/реальности / основа общества». Не «фабрика»!"
    ),
    idiom!(
        "face charges",
        r"(?i)\bfac(?:e|es|ed|ing)\s+(?:(?:a\s+|the\s+)?(?:criminal\s+|federal\s+|murder\s+|fraud\s+)?charge(?:s|\s+of)|(?:several|multiple)\s+charges)\b",
        "false_friend",
        "«Ему предъявлены обвинения», «ей грозит суд». Не «столкнуться с зарядами»."
    ),
    idiom!(
        "facility for languages",
        r"(?i)\bfacility\s+(?:for|with)\s+(?:foreign\s+)?languages\b",
        "false_friend",
        "«Способность к языкам», «ему легко даются языки». Не «языковое учреждение»."
    ),
    idiom!(
        "facility with languages",
        r"(?i)\bfacility\s+with\s+(?:languages?|words?|numbers?)\b",
        "false_friend",
        "«лёгкость/способность к языкам»; не «учреждение с языками»."
    ),
    idiom!(
        "fast friends",
        r"(?i)\bfast\s+friends\b",
        "false_friend",
        "«близкие, закадычные друзья»; не «быстрые друзья»."
    ),
    idiom!(
        "fastidious man",
        r"(?i)\bfastidious(?:ly)?\s+(?:man|woman|about|in|neat|clean)\b",
        "false_friend",
        "Привередливый, дотошный, чистоплюй; не «фастидиозный»."
    ),
    idiom!(
        "figure (person/number)",
        r"(?i)\b(?:authority|father|mother|public|shadowy|lone|key|central|historical|six[-\s]+figure|ballpark)\s+figures?\b",
        "false_friend",
        "Многозначное: «личность / персона / силуэт / сумма (six-figure)». Не «фигура тела»!"
    ),
    idiom!(
        "figure of speech",
        r"(?i)\bfigures?\s+of\s+speech\b",
        "false_friend",
        "«Оборот речи», «это я образно». Не «фигура из речи»."
    ),
    idiom!(
        "file a lawsuit",
        r"(?i)\bfile(?:s|d|ing)?\s+(?:a\s+)?(?:lawsuit|suit|complaint|charges)\b",
        "false_friend",
        "«подать иск / возбудить дело»; не «архивировать иск»."
    ),
    idiom!(
        "filing/kitchen cabinet",
        r"(?i)\b(?:shadow|war|kitchen|medicine|filing|display|liquor|curio|gun|china)\s+cabinets?\b",
        "false_friend",
        "Ложный друг: «шкаф / шкафчик / картотека» (в политике — «кабинет министров»). Не «рабочий кабинет»!"
    ),
    idiom!(
        "fine print",
        r"(?i)\b(?:fine|small)\s+print\b",
        "false_friend",
        "В договоре «мелкий шрифт», по смыслу «скрытые условия». Не «изящная печать»."
    ),
    idiom!(
        "first draft of the novel",
        r"(?i)\b(?:first|early|rough|initial|final|preliminary|revised)\s+drafts?\s+(?:of\s+(?:the|a|an|my|his|her|their|our|this)\s+)?(?:(?:manuscript|novel|book|chapter|report|proposal|bill|script|letter|agreement)s?|speech(?:es)?|treat(?:y|ies))\b",
        "false_friend",
        "У писателя «черновик», «первая редакция», в переговорах «проект договора». Не «сквозняк» и не призыв в армию."
    ),
    idiom!(
        "fiscal year",
        r"(?i)\bfiscal\s+year\b",
        "false_friend",
        "«финансовый/отчётный год»; не «фискальный год»."
    ),
    idiom!(
        "food/chemical preservative",
        r"(?i)\b(?:food|chemical|artificial|natural|wood|no|without|free\s+of)\s+preservatives?\b",
        "false_friend",
        "Опасный ложный друг: «консервант / пропитка». Никогда не «презерватив»!"
    ),
    idiom!(
        "forensic/hard evidence",
        r"(?i)\b(?:hard|circumstantial|forensic|compelling|physical|damning|conclusive|plant(?:ed)?)\s+evidence\b",
        "false_friend",
        "Ложный друг: «улики / вещественные доказательства / свидетельства». Не «очевидность»!"
    ),
    idiom!(
        "frequency/spectral band",
        r"(?i)\b(?:frequency|spectral|absorption|emission|radio|broad|narrow|narrower|wide|wavelength|energy)\s+bands?\b",
        "false_friend",
        "Многозначное: «диапазон / полоса (частот, спектра)». Не «банда» и не «группа»!"
    ),
    idiom!(
        "fringe benefits",
        r"(?i)\bfringe\s+benefits?\b",
        "false_friend",
        "«дополнительные льготы/бонусы»; не «бахрома выгоды»."
    ),
    idiom!(
        "fuel/false economy",
        r"(?i)\b(?:false|fuel|political|gig|shadow|war|local|global)\s+econom(?:y|ies)\b",
        "false_friend",
        "Многозначное: «ложная экономия / расход топлива / хозяйство». Не всегда «экономика»!"
    ),
    idiom!(
        "genial host/smile",
        r"(?i)\bgenial\s+(?:host|smile|manner|tone|fellow|man|voice|disposition|mood)\b",
        "false_friend",
        "Ложный друг: «радушный / добродушный / приветливый». Никогда не «гениальный»!"
    ),
    idiom!(
        "gross income",
        r"(?i)\bgross\s+(?:income|revenue|profit|weight|negligence)\b",
        "false_friend",
        "«валовой доход / явная халатность»; не «грязный/отвратительный»."
    ),
    idiom!(
        "handsome sum",
        r"(?i)\bhandsome\s+(?:sum|profit|reward|salary|return|margin|price)s?\b",
        "false_friend",
        "«Внушительный, изрядный». Не «красивый»."
    ),
    idiom!(
        "heated argument",
        r"(?i)\b(?:heated|bitter|loud|family|petty|winning|losing|get\s+into\s+an)\s+arguments?\b",
        "false_friend",
        "Ложный друг: в быту «ссора / перепалка / спор», не только «аргумент (довод)»!"
    ),
    idiom!(
        "heavy seas / fire",
        r"(?i)\bheavy\s+(?:seas?|fire|weather|traffic|smoker|drinker|fighting|casualties)\b",
        "false_friend",
        "heavy seas — бурное море; heavy fire — плотный огонь. Не «тяжёлый»."
    ),
    idiom!(
        "high noon / high time",
        r"(?i)\bhigh\s+(?:seas|noon|time|treason|court|summer)\b",
        "false_friend",
        "high noon — ровно полдень; high time — давно пора. Не «высокий полдень»."
    ),
    idiom!(
        "high school senior",
        r"(?i)\b(?:high(?:[-‐‑]|\s+)school|college)\s+seniors?\b",
        "false_friend",
        "В США «ученик выпускного класса», «студент последнего курса». Не «старший по школе» и не пенсионер."
    ),
    idiom!(
        "human tissue",
        r"(?i)\b(?:(?:human|living|soft|connective|scar|nerve|brain|muscle|damaged|healthy)\s+tissues?|tissue\s+(?:samples?|damage|cultures?))\b",
        "false_friend",
        "В биологии «ткань», scar tissue — «рубцовая ткань», tissue sample — «образец ткани». Не бумажная салфетка."
    ),
    idiom!(
        "idle threat",
        r"(?i)\bidle\s+(?:threat|talk|speculation|boast)\b",
        "false_friend",
        "«пустая угроза / праздные слова»; не «праздная угроза»."
    ),
    idiom!(
        "in charge of",
        r"(?i)\bin\s+charge\s+of\b",
        "false_friend",
        "«Руководит», «отвечает за». Не «в заряде» и не обязательно владеет тем, за что отвечает."
    ),
    idiom!(
        "inferiority complex",
        r"(?i)\binferiority\s+complex(?:es)?\b",
        "false_friend",
        "«Комплекс неполноценности». Не «сложность подчинённого положения»."
    ),
    idiom!(
        "intelligence agency",
        r"(?i)\bintelligence\s+(?:agency|community|officer|report|briefing|service|analyst|gathering|apparatus)\b",
        "false_friend",
        "«Разведка, разведданные». Не «интеллект, ум» в шпионском контексте."
    ),
    idiom!(
        "artificial intelligence",
        r"(?i)\bartificial\s+intelligence\b",
        "scifi_term",
        "Искусственный интеллект. Учитывай принятые в книге сокращения."
    ),
    idiom!(
        "human intelligence",
        r"(?i)\bhuman\s+intelligence\b",
        "false_friend",
        "По контексту — человеческий интеллект или агентурная разведка (HUMINT)."
    ),
    idiom!(
        "intelligence report",
        r"(?i)\bintelligence\s+(?:reports?|briefings?|assessments?|estimates?)\b",
        "false_friend",
        "«Донесение разведки», «разведсводка». Не «отчёт об интеллекте»."
    ),
    idiom!(
        "intelligent life/design",
        r"(?i)\bintelligent\s+(?:life|species|beings?|conversation|question|decision|design|woman|man)\b",
        "false_friend",
        "Ложный друг: «разумный / умный / толковый». Не «интеллигентный»!"
    ),
    idiom!(
        "intimate knowledge",
        r"(?i)\bintimate\s+(?:knowledge|understanding|details?|acquaintance)\b",
        "false_friend",
        "Глубокое, доскональное знание; подробности из первых рук. Не «интимный»."
    ),
    idiom!(
        "just deserts",
        r"(?i)\bjust\s+deserts\b",
        "false_friend",
        "«заслуженное возмездие, по заслугам»; не «справедливые десерты»."
    ),
    idiom!(
        "leading question",
        r"(?i)\bleading\s+question\b",
        "false_friend",
        "«наводящий вопрос»; не «ведущий вопрос»."
    ),
    idiom!(
        "liberal arts",
        r"(?i)\bliberal\s+arts\b",
        "false_friend",
        "«гуманитарные науки / общее образование»; не «либеральные искусства»."
    ),
    idiom!(
        "liberal helping",
        r"(?i)\bliberal\s+(?:amount|helping|dose|sprinkling|application|quantities|hand)s?\b",
        "false_friend",
        "«Щедрый, обильный». Не «либеральный»."
    ),
    idiom!(
        "liquid nitrogen",
        r"(?i)\bliquid\s+nitrogen\b",
        "false_friend",
        "Хладагент «жидкий азот» (N₂). Не «жидкий нитроген». Не путайте с dry ice — «сухим льдом» из углекислого газа."
    ),
    idiom!(
        "loaded magazine",
        r"(?i)\b(?:empty|loaded|spare|full|rifle|pistol|thirty[-\s]round|drum)\s+magazines?\b",
        "false_friend",
        "«Магазин оружия, обойма». Не «журнал»."
    ),
    idiom!(
        "lunatic asylum/fringe",
        r"(?i)\b(?:lunatic\s+(?:asylum|fringe|plan|idea)|raving\s+lunatic)\b",
        "false_friend",
        "Ложный друг: «сумасшедший / псих / маргиналы / психбольница». Не «лунатик (сомнамбула)»!"
    ),
    idiom!(
        "magazine release",
        r"(?i)\b(?:magazine\s+(?:release|catch|well|spring)|spare\s+magazines?\s+of\s+ammunition|(?:empty|loaded|fresh|full)\s+magazine\s+into\s+(?:the|his|her|my|a)\s+(?:pistol|rifle|gun))\b",
        "false_friend",
        "У оружия magazine — «магазин», magazine release — «защёлка магазина». Не «выпуск журнала» и не «обойма»."
    ),
    idiom!(
        "magnetic personality",
        r"(?i)\b(?:magnetic|larger\s+than\s+life)\s+personality\b",
        "false_friend",
        "Притягательная, яркая натура; не «магнитная личность»."
    ),
    idiom!(
        "major issue/breakthrough",
        r"(?i)\bmajor\s+(?:issue|problem|breakthrough|role|drawback|change|shift|concern|player|threat|league|general)\b",
        "false_friend",
        "Ложный друг: «крупный / главный / серьёзный / решающий» (в армии — «майор»). Не «мажор»!"
    ),
    idiom!(
        "marine/press corps",
        r"(?i)\b(?:marine|diplomatic|press|peace|officer|signal|army|engineering|medical|ballet)\s+corps\b",
        "false_friend",
        "Ложный друг (не путать с corpse!): «корпус (морской пехоты, дипломатический) / пул прессы». Не «труп»!"
    ),
    idiom!(
        "military decoration",
        r"(?i)\b(?:military|war|highest|battlefield|posthumous|interior)\s+decorations?\b",
        "false_friend",
        "Ложный друг: «боевая награда / орден» (interior ~ отделка/убранство). Не «театральная декорация»!"
    ),
    idiom!(
        "military intelligence",
        r"(?i)\b(?:military|foreign|central|signals|enemy|naval|defense|defence|gather|gathering)\s+intelligence\b",
        "false_friend",
        "Ложный друг: «разведка / разведданные / сведения». Не «интеллигенция» и не «интеллект»!"
    ),
    idiom!(
        "minute details",
        r"(?i)\bminute\s+(?:details?|differences?|quantities?|amounts?)\b",
        "false_friend",
        "«мельчайшие подробности»; не «минутные детали»."
    ),
    idiom!(
        "mission/damage control",
        r"(?i)\b(?:mission|flight|air\s+traffic|damage|crowd|birth|quality|ground|fire)\s+control\b",
        "false_friend",
        "Многозначное: «ЦУП / управление полётом / борьба за живучесть / сдерживание». Не калькируйте «контроль»!"
    ),
    idiom!(
        "murder of crows",
        r"(?i)\bmurder\s+of\s+crows\b",
        "false_friend",
        "«стая ворон (коллективное сущ.)»; не «убийство ворон»."
    ),
    idiom!(
        "my charge",
        r"(?i)\b(?:my|his|her|their)\s+(?:young|little|new)\s+charges?\b",
        "false_friend",
        "Подопечный, воспитанник. Не «обвинение»."
    ),
    idiom!(
        "naval officer",
        r"(?i)\b(?:commanding|petty|warrant|executive|first)\s+officer\b",
        "false_friend",
        "Морские и военные звания: командир, старшина, уорент-офицер, старпом. Не «офицер» наугад."
    ),
    idiom!(
        "nerve agent",
        r"(?i)\bnerve\s+(?:agent|gas|centre|center)s?\b",
        "false_friend",
        "«Нервно-паралитическое ОВ, газ». Не «нервный агент»."
    ),
    idiom!(
        "nice distinction",
        r"(?i)\bnice\s+(?:distinction|point|difference|touch|judgement|judgment)\b",
        "false_friend",
        "«Тонкий, едва уловимый». Не «приятный, милый»."
    ),
    idiom!(
        "notorious criminal",
        r"(?i)\bnotorious\s+(?:criminal|killer|prison|gang|district|for)\b",
        "false_friend",
        "Печально известный, пресловутый; не «нотариальный»."
    ),
    idiom!(
        "novel approach/virus",
        r"(?i)\bnovel\s+(?:idea|approach|concept|virus|method|way|solution|technique|strategy|compound)\b",
        "false_friend",
        "Ложный друг (прил.): «новый / оригинальный / ранее неизвестный». Не «роман» и не «новелла»!"
    ),
    idiom!(
        "officer on duty",
        r"(?i)\b(?:officers?\s+on\s+duty|duty\s+officers?)\b",
        "false_friend",
        "«Дежурный офицер», в участке «дежурный полицейский». Не «чиновник на долге»."
    ),
    idiom!(
        "orchestra conductor",
        r"(?i)\b(?:orchestra\s+conductors?|conductor\s+of\s+the\s+(?:symphony\s+)?orchestra)\b",
        "false_friend",
        "«Дирижёр оркестра». Не «проводник» и не «кондуктор»."
    ),
    idiom!(
        "out of one's element / the elements",
        r"(?i)\b(?:(?:out\s+of|in)\s+(?:one['’]s|his|her|their|my|your|our)\s+element|(?:brav(?:e|ed|ing)|exposed\s+to|against)\s+the\s+elements)\b",
        "false_friend",
        "Многозначное: «в своей тарелке / стихия / непогода». Не «химические элементы»!"
    ),
    idiom!(
        "outstanding debts",
        r"(?i)\boutstanding\s+(?:debts?|invoices?|balances?|obligations?)\b",
        "false_friend",
        "«непогашенные долги/счета»; не «выдающиеся долги»."
    ),
    idiom!(
        "party to the agreement",
        r"(?i)\bparty\s+to\s+(?:the\s+)?(?:agreement|contract|treaty|dispute)\b",
        "false_friend",
        "«сторона соглашения/спора»; не «вечеринка»."
    ),
    idiom!(
        "patent nonsense",
        r"(?i)\bpatent\s+(?:nonsense|lie|absurdity|rubbish)\b",
        "false_friend",
        "«явная чушь / очевидная ложь»; не «патентная чушь»."
    ),
    idiom!(
        "pathetic excuse/sight",
        r"(?i)\bpathetic\s+(?:excuse|attempt|sight|creature|loser|effort|lie|figure|fallacy|display)\b",
        "false_friend",
        "Ложный друг: «жалкий / убогий / ничтожный». Никогда не «патетический / возвышенный»!"
    ),
    idiom!(
        "personal effects",
        r"(?i)\bpersonal\s+effects\b",
        "false_friend",
        "При выдаче имущества «личные вещи», нередко вещи погибшего. Не «персональные эффекты»."
    ),
    idiom!(
        "physician",
        r"(?i)\b(?:(?:a|the|my|ship['’]s|attending)\s+physician)\b",
        "false_friend",
        "Врач, не «физик» (physicist)."
    ),
    idiom!(
        "plastic explosive",
        r"(?i)\bplastic\s+(?:explosives?|surgery|money|deformation|surgeon)\b",
        "false_friend",
        "plastic explosive — пластид; plastic money — банковская карта. Не «пластиковый» по умолчанию."
    ),
    idiom!(
        "police/relay baton",
        r"(?i)\b(?:police|riot|rubber|stun|conductor['’]s|relay|pass\s+the)\s+batons?\b",
        "false_friend",
        "Ложный друг: «дубинка / дирижёрская или эстафетная палочка». Не «батон хлеба»!"
    ),
    idiom!(
        "portrait artist",
        r"(?i)\bportrait\s+artists?\b",
        "false_friend",
        "«Портретист», «художник, пишущий портреты». Не «портретный артист»."
    ),
    idiom!(
        "preservatives",
        r"(?i)\b(?:preservative[-\s]free|(?:no|without|added|artificial|natural|chemical)\s+preservatives?)\b",
        "false_friend",
        "«Консерванты» в еде. Не «консерваторы» и не «предохранители»."
    ),
    idiom!(
        "pretend to be/know",
        r"(?i)\b(?:pretend|pretends|pretended|pretending)\s+(?:to\s+be|not\s+to|to\s+know|to\s+sleep|to\s+care|that)\b",
        "false_friend",
        "Ложный друг: «притворяться / делать вид». Не «претендовать»!"
    ),
    idiom!(
        "principal investigator",
        r"(?i)\bprincipal\s+(?:investigators?|authors?|characters?|causes?|reasons?|objectives?|concerns?|suspects?)\b",
        "false_friend",
        "В науке «руководитель исследования», у детектива «главный подозреваемый». Principal здесь «главный», не «принципиальный»."
    ),
    idiom!(
        "private chambers",
        r"(?i)\b(?:(?:private|royal|the\s+judge['’]s|judge['’]s)\s+chambers|in\s+chambers)\b",
        "false_friend",
        "Покои; у судьи — кабинет, in chambers — в закрытом порядке. Не «камеры»."
    ),
    idiom!(
        "public address system",
        r"(?i)\b(?:public(?:[-‐‑]|\s+)address|pa)\s+systems?\b",
        "false_friend",
        "В здании или на корабле «система оповещения», в сцене «по громкой связи». Не «система публичных адресов»."
    ),
    idiom!(
        "purple prose",
        r"(?i)\bpurple\s+prose\b",
        "false_friend",
        "«цветистая, напыщенная проза»; не «фиолетовая проза»."
    ),
    idiom!(
        "repair to",
        r"(?i)\b(?:repaired\s+to\s+(?:the|his|her|their|my|your|our)|to\s+repair\s+to\s+(?:the|his|her|their|my|your|our))\b",
        "false_friend",
        "«удалиться, уйти (книжн.: to repair to the library)»; не «починить до»."
    ),
    idiom!(
        "research/apartment complex",
        r"(?i)\b(?:military[-\s]+industrial|apartment|underground|research|industrial|office|housing|prison|temple)\s+complex(?:es)?\b",
        "false_friend",
        "Контекст: «комплекс зданий / жилой комплекс / ВПК». Не путать с психологическим комплексом."
    ),
    idiom!(
        "research/military facility",
        r"(?i)\b(?:research|medical|military|detention|storage|nuclear|secret|underground|testing|production|launch)\s+facilit(?:y|ies)\b",
        "false_friend",
        "Многозначное: «объект / комплекс / база / учреждение». Не «способность» и не «удобство»!"
    ),
    idiom!(
        "resume transmission",
        r"(?i)\bresume(?:s|d)?\s+(?:the\s+)?(?:transmission|signal|broadcast|course|flight|countdown|operations?|fire|breathing)\b",
        "false_friend",
        "«Возобновить». Не «резюме»."
    ),
    idiom!(
        "rock / cover band",
        r"(?i)\b(?:rock|jazz|tribute|cover|boy|girl|marching|brass|house)\s+bands?\b",
        "false_friend",
        "«Группа, ансамбль, оркестр». Не «банда» и не «полоса»."
    ),
    idiom!(
        "round in the chamber",
        r"(?i)\b(?:rounds?|cartridges?|bullets?)\s+in\s+(?:the|its|his|her|my|your)\s+chamber\b",
        "false_friend",
        "У пистолета «патрон в патроннике», у револьвера «патрон в каморе барабана». Не «пуля в камере»."
    ),
    idiom!(
        "routine check/patrol",
        r"(?i)\broutine\s+(?:checks?|inspections?|patrols?|procedures?|maintenance|operations?|scans?|sweeps?|flights?|missions?)\b",
        "false_friend",
        "Ложный друг: «плановый / штатный / дежурный / обычный». Не всегда негативно «рутинный»!"
    ),
    idiom!(
        "sales figures",
        r"(?i)\b(?:sales|revenue|trade)\s+figures\b",
        "false_friend",
        "«Данные о продажах», «объём продаж». Не «фигуры продаж»."
    ),
    idiom!(
        "saline solution",
        r"(?i)\b(?:saline|aqueous|nutrient|sterile|chemical|buffer)\s+solutions?\b",
        "false_friend",
        "«Раствор». Не «решение задачи»."
    ),
    idiom!(
        "satin fabric",
        r"(?i)\b(?:(?:white|black|red|blue|pink|silk|crushed)\s+satin|satin\s+(?:dress|gown|sheets?|ribbon|lining|finish|gloves?))\b",
        "false_friend",
        "Ложный друг: «атлас / атласный» (шёлковая блестящая ткань). Не хлопковый «сатин»!"
    ),
    idiom!(
        "sense of direction",
        r"(?i)\b(?:sense\s+of|stage|art|wrong|opposite|general)\s+directions?\b",
        "false_friend",
        "Ложный друг: «направление / чувство ориентации / ремарки / режиссура». Не «дирекция»!"
    ),
    idiom!(
        "sensible advice",
        r"(?i)\bsensible\s+(?:advice|shoes|clothes|woman|man|girl|choice|decision|idea|person)\b",
        "false_friend",
        "Sensible — разумный, практичный (обувь — удобная). «Сентиментальный» и «чувствительный» — нет."
    ),
    idiom!(
        "sensible choice/person",
        r"(?i)\bsensible\s+(?:decision|choice|plan|person|man|woman|approach|solution|shoes|idea|thing|precaution)\b",
        "false_friend",
        "Ложный друг: «разумный / здравомыслящий / практичный». Не «чувствительный / сенситивный»!"
    ),
    idiom!(
        "sensible precautions",
        r"(?i)\bsensible\s+(?:precautions?|measures?|safeguards?)\b",
        "false_friend",
        "«Разумные меры предосторожности». Не «чувствительные предосторожности»."
    ),
    idiom!(
        "sensitive data",
        r"(?i)\bsensitive\s+(?:data|information|documents?|material|issues?|topics?)\b",
        "false_friend",
        "«Секретные, деликатные сведения». Не «чувствительные данные» в смысле ранимых."
    ),
    idiom!(
        "shell casing",
        r"(?i)\b(?:(?:shell|cartridge)\s+cas(?:e|es|ing|ings)|spent\s+(?:shells?|casings?|cartridges?))\b",
        "false_friend",
        "После выстрела на полу обычно «стреляная гильза». Не «оболочка снаряда». Уточните, что именно нашли."
    ),
    idiom!(
        "ship's list",
        r"(?i)\b(?:(?:starboard|port|heavy|slight|dangerous)\s+list|listing\s+(?:heavily\s+)?to\s+(?:port|starboard))\b",
        "false_friend",
        "Морской термин: «крен / крениться (на левый/правый борт)». Не «список»!"
    ),
    idiom!(
        "silicon chip",
        r"(?i)\bsilicon\s+(?:chips?|wafers?|crystals?|substrates?|solar\s+cells?|semiconductors?)\b",
        "false_friend",
        "В электронике «кремниевый чип», «кремниевая пластина». Не «силиконовый» — силикон по-английски silicone."
    ),
    idiom!(
        "six-figure salary",
        r"(?i)\b(?:six|seven|eight|five)[-\s]figure\s+(?:salary|sum|deal|income|settlement|bonus)\b",
        "false_friend",
        "«Шестизначная сумма» в фунтах или долларах. Не «шестифигурная зарплата»."
    ),
    idiom!(
        "stay of execution / flawless execution",
        r"(?i)\b(?:stay\s+of\s+execution|(?:flawless|poor|summary|public|code|tactical)\s+execution)\b",
        "false_friend",
        "Ложный друг: «смертная казнь / расстрел» или «исполнение (плана/кода)». Не «экзекуция (порка)»!"
    ),
    idiom!(
        "suspension of disbelief",
        r"(?i)\bsuspension\s+of\s+disbelief\b",
        "false_friend",
        "«Готовность верить вымыслу, подавление недоверия». Не корявое «приостановка неверия»."
    ),
    idiom!(
        "sympathetic character/ear",
        r"(?i)\bsympathetic\s+(?:character|ear|listener|smile|tone|look|glance|nervous|response|vibration|magic)\b",
        "false_friend",
        "Ложный друг: «вызывающий сочувствие / участливый / симпатическая (н.с.)». Не «симпатичный (красивый)»!"
    ),
    idiom!(
        "take office",
        r"(?i)\b(?:take|takes|took|taken|hold|holds|held|leave|leaves|left|run\s+for)\s+office\b",
        "false_friend",
        "«Занять пост, прийти к власти». Не «занимать офис»."
    ),
    idiom!(
        "terminal velocity",
        r"(?i)\bterminal\s+(?:velocity|illness|cancer|patient|stage|moraine|diagnosis)\b",
        "false_friend",
        "«Предельная скорость»; terminal illness — смертельная болезнь. Не «терминал»."
    ),
    idiom!(
        "terrific job",
        r"(?i)\bterrific\s+(?:job|news|idea|work|guy|woman|place|success)\b",
        "false_friend",
        "«Отличный, потрясающий» — похвала. Не «ужасающий»."
    ),
    idiom!(
        "test subject",
        r"(?i)\b(?:test|human|experimental|lab|research)\s+subjects?\b",
        "false_friend",
        "«Испытуемый, подопытный». Не «тема, предмет исследования»."
    ),
    idiom!(
        "the writer's craft",
        r"(?i)\b(?:(?:the|his|her|their)\s+(?:writer['’]s\s+)?craft\s+of|(?:ply|plies|plied|hone[sd]?|honing)\s+(?:his|her|their)\s+(?:craft|trade))\b",
        "false_friend",
        "Мастерство, ремесло; не «корабль» и не «крафт»."
    ),
    idiom!(
        "track/criminal record",
        r"(?i)\b(?:track|criminal|medical|service|police|clean|for\s+the|on\s+the|broken)\s+records?\b",
        "false_friend",
        "Многозначное: «послужной список / судимость / медкарта / для протокола / пластинка». Не «рекорд»!"
    ),
    idiom!(
        "train conductor",
        r"(?i)\b(?:train|railway|railroad|bus|tram|streetcar)\s+conductors?\b",
        "false_friend",
        "В поезде «проводник» или «начальник поезда», в автобусе «кондуктор». Уточните обязанности, не «дирижёр»."
    ),
    idiom!(
        "valid point",
        r"(?i)\bvalid\s+(?:points?|arguments?|objections?|reasons?|concerns?|questions?|excuses?)\b",
        "false_friend",
        "В споре «веский довод», «справедливое замечание». You have a valid point — «тут вы правы», не «валидная точка»."
    ),
    idiom!(
        "velvet glove/dress",
        r"(?i)\b(?:(?:red|black|blue|green|crushed|silk\s+and)\s+velvet|velvet\s+(?:gloves?|dress(?:es)?|curtains?|voice|box(?:es)?|lining|ropes?))\b",
        "false_friend",
        "Ложный друг: «бархат / бархатный» (velvet glove — мягкость снаружи). Не рубчатый «вельвет» (corduroy)!"
    ),
    idiom!(
        "vessel (ship/blood)",
        r"(?i)\b(?:blood|naval|cargo|merchant|research|space|pressure|war|sailing|fishing|enemy|alien)\s+vessels?\b",
        "false_friend",
        "Многозначное: «судно / корабль» (в анатомии и технике — «сосуд»). Следите за регистром."
    ),
    idiom!(
        "virtually impossible",
        r"(?i)\bvirtually\s+(?:impossible|all|every|no|nothing|identical|unknown)\b",
        "false_friend",
        "Практически, почти. Не «виртуально»."
    ),
    idiom!(
        "wedding band",
        r"(?i)\bwedding\s+bands?\b",
        "false_friend",
        "На пальце «обручальное кольцо», на сцене «музыканты на свадьбе». Не «свадебная лента»."
    ),
    idiom!(
        "wild speculation",
        r"(?i)\b(?:wild|pure|idle|mere|stock\s+market)\s+speculation\b",
        "false_friend",
        "Домыслы, догадки; лишь на бирже — спекуляция."
    ),
    idiom!(
        "yield (output/nuclear)",
        r"(?i)\b(?:high|low|nuclear|warhead|crop|energy|thermal|kiloton|megaton)[-\s]+yield\b",
        "false_friend",
        "Многозначное: «мощность (заряда) / выход (продукта) / урожайность». Не «уступка»!"
    ),
    idiom!(
        "yield strength",
        r"(?i)\byield\s+(?:strengths?|stress(?:es)?|points?)\b",
        "false_friend",
        "О металле — «предел текучести», начало пластической деформации. Не «сила выхода» и не предел прочности."
    ),
    idiom!(
        "yield to",
        r"(?i)\byield(?:s|ed|ing)?\s+(?:to|the\s+(?:right\s+of\s+way|floor|ground))\b",
        "false_friend",
        "«Уступить, дать дорогу». Не «приносить урожай»."
    ),
    idiom!(
        "yield to pressure",
        r"(?i)\byield(?:s|ed|ing)?\s+to\s+(?:pressure|temptation|demands?|oncoming|the\s+inevitable)\b",
        "false_friend",
        "Уступить, поддаться; на дороге — пропустить. Не «приносить доход»."
    ),
    // --- uk_usage ---
    idiom!(
        "a bit of a faff",
        r"(?i)\b(?:a\s+bit\s+of\s+a|such\s+a|a\s+right|too\s+much\s+of\s+a)\s+faff\b",
        "uk_usage",
        "«Мороки хватает», «та ещё возня». Не передавайте британское преуменьшение буквально как «немножко»."
    ),
    idiom!(
        "a damp squib",
        r"(?i)\b(?:a\s+)?damp\s+squibs?\b",
        "uk_usage",
        "«Пшик», «сплошное разочарование» после больших ожиданий. Не «сырой кальмар»."
    ),
    idiom!(
        "a fortnight later",
        r"(?i)\b(?:a\s+fortnight\s+(?:later|ago|today|tomorrow)|in\s+a\s+fortnight|for\s+a\s+fortnight|fortnight['’]s\s+(?:leave|holiday))\b",
        "uk_usage",
        "Fortnight — «две недели», a fortnight later — «две недели спустя». Не «четырнадцать ночей спустя»."
    ),
    idiom!(
        "A&E / GP surgery",
        r"(?i)\b(?:A\s*&\s*E|(?:GP|doctor['’]s|dental|morning)\s+surgery)\b",
        "uk_usage",
        "Брит. A&E — приёмный покой; surgery — приём врача, кабинет. Не «хирургия»."
    ),
    idiom!(
        "all mouth and no trousers",
        r"(?i)\ball\s+mouth\s+and\s+no\s+trousers\b",
        "uk_usage",
        "«хвастун / только языком треплет»; не «рот без штанов»."
    ),
    idiom!(
        "bang to rights",
        r"(?i)\bbang\s+to\s+rights\b",
        "uk_usage",
        "«с поличным / прямо на месте»; не «бум до прав»."
    ),
    idiom!(
        "bangers and mash",
        r"(?i)\bbangers\s+and\s+mash\b",
        "uk_usage",
        "«колбаски с картофельным пюре (пабная классика)»; не «петарды и пюре»."
    ),
    idiom!(
        "bee's knees",
        r"(?i)\bbee['’]s\s+knees\b",
        "uk_usage",
        "«высший класс / что надо»; не «коленки пчелы»."
    ),
    idiom!(
        "belt up",
        r"(?i)\bbelt\s+up\b",
        "uk_usage",
        "«заткнись / пристегнись (по контексту)»; не только «застегнуть ремень»."
    ),
    idiom!(
        "bits and bobs",
        r"(?i)\bbits\s+and\s+bobs\b",
        "uk_usage",
        "Британизм: «всякая мелочёвка / всячина / по мелочи». Не «кусочки и бобы»."
    ),
    idiom!(
        "block of flats",
        r"(?i)\bblocks?\s+of\s+flats\b",
        "uk_usage",
        "«многоквартирный дом»; не «блок квартир»."
    ),
    idiom!(
        "Bob's your uncle",
        r"(?i)\bbob['’]s\s+your\s+uncle\b",
        "uk_usage",
        "Брит. идиома: «и дело в шляпе / и готово / вот и вся премудрость». Не «Боб — твой дядя»!"
    ),
    idiom!(
        "bog-standard",
        r"(?i)\bbog[-\s]standard\b",
        "uk_usage",
        "Самый заурядный, стандартный. Болота нет."
    ),
    idiom!(
        "bottle out",
        r"(?i)\b(?:(?:bottled|bottling)\s+out|(?:[a-z]+['’](?:ll|d)|to|won['’]t|wouldn['’]t|don['’]t|didn['’]t|never|not|would|will|can|could|might|should|he|she|they|i|we|you|who)\s+bottles?\s+out)\b",
        "uk_usage",
        "«струсить / дать задний ход»; не «вылить из бутылки»."
    ),
    idiom!(
        "British public school",
        r"(?i)\b(?:british|english|posh|old|elite|boarding|fee[-\s]+paying|eton)\s+public\s+schools?\b",
        "uk_usage",
        "Реалия UK: «элитная частная школа-пансион» (прямо противоположно US «государственная школа»!)."
    ),
    idiom!(
        "bubble and squeak",
        r"(?i)\bbubble\s+and\s+squeak\b",
        "uk_usage",
        "«британское блюдо из жареной картошки с капустой»; не «пузыри и писк»."
    ),
    idiom!(
        "budge up",
        r"(?i)\bbudge\s+up\b",
        "uk_usage",
        "«подвинься / сдвинься»; не «сдвинь вверх»."
    ),
    idiom!(
        "cack-handed",
        r"(?i)\bcack[- ]handed\b",
        "uk_usage",
        "«неуклюжий / неумелый»; не «леворукий по-какашке»."
    ),
    idiom!(
        "can't be arsed",
        r"(?i)\bcan['’]t\s+be\s+arsed\b",
        "uk_usage",
        "«лень / неохота возиться»; не переводить буквально."
    ),
    idiom!(
        "car bonnet",
        r"(?i)\b(?:(?:car|under\s+the|pop\s+the|open\s+the|lift\s+the)\s+bonnet|bonnet\s+of\s+the\s+car)\b",
        "uk_usage",
        "Британизм: «капот автомобиля» (US: hood). Не «чепчик»!"
    ),
    idiom!(
        "car boot",
        r"(?i)\b(?:(?:car|open\s+the|pop\s+the|slam\s+the|in\s+the|out\s+of\s+the)\s+boot|boot\s+of\s+the\s+car)\b",
        "uk_usage",
        "Британизм: «багажник автомобиля» (US: trunk). Не «ботинок»!"
    ),
    idiom!(
        "car park",
        r"(?i)\bcar(?:[-‐‑]|\s+)parks?\b",
        "uk_usage",
        "«Автостоянка», «парковка». Не «автопарк» — по-русски это обычно совокупность машин или предприятие."
    ),
    idiom!(
        "carry coals to Newcastle",
        r"(?i)\bcarry(?:ing)?\s+coals\s+to\s+Newcastle\b",
        "uk_usage",
        "«возить уголь в Ньюкасл / ехать в Тулу со своим самоваром»; не буквально."
    ),
    idiom!(
        "chalk and cheese",
        r"(?i)\bchalk\s+and\s+cheese\b",
        "uk_usage",
        "Брит. «Как небо и земля, совершенно разные». Не «мел и сыр»."
    ),
    idiom!(
        "cheeky pint/grin",
        r"(?i)\bcheeky\s+(?:pint|drink|grin|smile|bastard|bugger|remark|little|beer|nandos|look)\b",
        "uk_usage",
        "Британизм: «нахальный / озорной»; cheeky pint — «пропустить по кружечке (тайком/для души)». Не «щекастый»."
    ),
    idiom!(
        "chemist's",
        r"(?i)\b(?:(?:at|to|into)\s+the\s+chemist['’]s|chemist['’]s\s+shop)\b",
        "uk_usage",
        "Брит. аптека, не «химик»."
    ),
    idiom!(
        "chuffed to bits",
        r"(?i)\b(?:chuffed\s+(?:to\s+bits|to\s+pieces|with|about|that|for)|(?:i['’]m|i\s+was|he\s+was|she\s+was|we\s+were|they\s+were|he['’]s|she['’]s|we['’]re|they['’]re|looked|seemed|really|quite|well|so|dead|absolutely|pretty|rather|right|very)\s+chuffed)\b",
        "uk_usage",
        "Разговорное «очень рад», «доволен как слон». To bits усиливает восторг. Не «пыхтит» — это уже chuff о паровозе."
    ),
    idiom!(
        "cock-up / balls-up",
        r"(?i)\b(?:cock|balls|bollocks)[-\s]up\b",
        "uk_usage",
        "Брит. «Прокол, всё запороли». Не про петухов и анатомию."
    ),
    idiom!(
        "codswallop",
        r"(?i)\b(?:a\s+load\s+of\s+)?codswallop\b",
        "uk_usage",
        "«ахинея, чепуха»; не «треска» (cod)."
    ),
    idiom!(
        "come a cropper",
        r"(?i)\b(?:come|comes|came|coming)\s+a\s+cropper\b",
        "uk_usage",
        "«потерпеть фиаско / свернуть шею»; не «прийти к фермеру»."
    ),
    idiom!(
        "common or garden",
        r"(?i)\bcommon\s+or\s+garden\b",
        "uk_usage",
        "«обыкновенный, заурядный»; не «обычный или садовый»."
    ),
    idiom!(
        "cost a bomb",
        r"(?i)\bcost(?:s|ing)?\s+a\s+bomb\b",
        "uk_usage",
        "«стоить бешеных денег»; не «стоить бомбу»."
    ),
    idiom!(
        "cotton on",
        r"(?i)\bcotton(?:s|ed|ing)?\s+on\b",
        "uk_usage",
        "«сообразить, допетрить»; не «приклеиться хлопком»."
    ),
    idiom!(
        "council flat",
        r"(?i)\bcouncil\s+(?:flats?|houses?|housing|estates?)\b",
        "uk_usage",
        "«Муниципальная квартира», estate — «квартал социального жилья». Не «дом совета» и не ведомственная дача."
    ),
    idiom!(
        "curate's egg",
        r"(?i)\bcurate['’]s\s+egg\b",
        "uk_usage",
        "Брит. «Смесь хорошего и плохого, местами неплохо». Не «яйцо курата»."
    ),
    idiom!(
        "daft as a brush",
        r"(?i)\bdaft\s+as\s+a\s+brush\b",
        "uk_usage",
        "«глупенький, с прибабахом»; не «глупый как щётка»."
    ),
    idiom!(
        "dodgy",
        r"(?i)\bdodgy\s+(?:knee|back|deal|character|bloke|memory|ticker|business|area|wiring|ladder)s?\b",
        "uk_usage",
        "Брит. «Сомнительный, мутный» или «неисправный» (dodgy knee). Не «уклончивый»."
    ),
    idiom!(
        "dodgy deal/bloke",
        r"(?i)\bdodgy\s+(?:deal|bloke|guy|stomach|knee|area|character|business|place|wiring|past|stuff)\b",
        "uk_usage",
        "Британизм: «мутный / сомнительный / ненадёжный / барахлящий» (dodgy stomach — несварение)."
    ),
    idiom!(
        "dog's dinner",
        r"(?i)\bdog['’]s\s+(?:dinner|breakfast)\b",
        "uk_usage",
        "Брит. «Бардак, тяп-ляп»; dressed up like — вырядиться. Не «собачий ужин»."
    ),
    idiom!(
        "donkey's years",
        r"(?i)\bdonkey['’]s\s+years\b",
        "uk_usage",
        "Брит. «Сто лет, целая вечность». Не «ослиные годы»."
    ),
    idiom!(
        "drop a clanger",
        r"(?i)\bdrop(?:s|ped|ping)?\s+a\s+clanger\b",
        "uk_usage",
        "«ляпнуть / допустить промашку»; не «уронить колокол»."
    ),
    idiom!(
        "electric torch",
        r"(?i)\b(?:(?:electric|pocket|led|battery|handheld|heavy|shine\s+a|shone\s+a|beam\s+of\s+a)\s+torch|torch\s+(?:beam|battery|batteries|light))\b",
        "uk_usage",
        "Британизм: «фонарик» (US: flashlight). Не «факел» (если действие не в подземелье/средневековье)!"
    ),
    idiom!(
        "estate agent",
        r"(?i)\bestate\s+agents?\b",
        "uk_usage",
        "Британский «агент по недвижимости», «риелтор». Не «управляющий поместьем». At the estate agent’s — «в агентстве»."
    ),
    idiom!(
        "estate car",
        r"(?i)\bestate\s+car\b",
        "uk_usage",
        "«автомобиль-универсал»; не «помещичья машина»."
    ),
    idiom!(
        "faff about",
        r"(?i)\bfaff(?:s|ed|ing)?\s+(?:about|around)\b",
        "uk_usage",
        "Возиться попусту, копаться."
    ),
    idiom!(
        "first floor",
        r"(?i)\b(?:first|ground)(?:[-‐‑]|\s+)floors?\b",
        "uk_usage",
        "В Британии ground floor — «первый этаж», first floor — «второй». Не переносите американскую нумерацию в лондонскую сцену."
    ),
    idiom!(
        "fiver / tenner",
        r"(?i)\b(?:a\s+)?(?:fiver|tenner)\b",
        "uk_usage",
        "«пятёрка / десятка (о фунтах)»; не «пятеро / десятеро»."
    ),
    idiom!(
        "flatmate",
        r"(?i)\bflatmates?\b",
        "uk_usage",
        "«сосед по квартире»; не «плоский товарищ»."
    ),
    idiom!(
        "fortnight",
        r"(?i)\bfortnight(?:ly|s)?\b",
        "uk_usage",
        "Брит. «Две недели». Не «четырнадцать ночей»."
    ),
    idiom!(
        "full English breakfast",
        r"(?i)\bfull\s+english\s+breakfasts?\b",
        "uk_usage",
        "«Традиционный английский завтрак» — сытный и горячий, обычно с яичницей и беконом. Не путайте с континентальным."
    ),
    idiom!(
        "full of beans",
        r"(?i)\bfull\s+of\s+beans\b",
        "uk_usage",
        "«бодрый, полный энтузиазма»; не «полный бобов»."
    ),
    idiom!(
        "get the hump",
        r"(?i)\b(?:get|gets|got|getting)\s+the\s+hump\b",
        "uk_usage",
        "«надуться, обидеться»; не «получить горб»."
    ),
    idiom!(
        "give someone a bell",
        r"(?i)\b(?:give|gives|gave|given|giving)\s+(?:[a-z]+(?:['’][a-z]+)?\s+){1,3}a\s+bell\b",
        "uk_usage",
        "«Звякнуть», «позвонить». Не «подарить колокольчик»."
    ),
    idiom!(
        "go spare",
        r"(?i)\b(?:go|goes|going|went|gone)\s+spare\b",
        "uk_usage",
        "«взбеситься / выйти из себя»; не «пойти в запас»."
    ),
    idiom!(
        "grass someone up",
        r"(?i)\bgrass(?:es|ed|ing)?\s+(?:me|you|him|her|us|them|someone|somebody|(?:my|his|her|your|our|their|[a-z]+['’]s)\s+mate)\s+up\b",
        "uk_usage",
        "Уличное «сдать», «настучать на кого-то», обычно властям. Не про траву и не про драку."
    ),
    idiom!(
        "gutted (upset)",
        r"(?i)\b(?:absolutely|totally|really|completely|utterly|properly|feel|felt|was|were)\s+gutted\b",
        "uk_usage",
        "Британизм: «убит горем / страшно расстроен / раздавлен». Не буквально «выпотрошен»!"
    ),
    idiom!(
        "hard shoulder",
        r"(?i)\bhard\s+shoulders?\b",
        "uk_usage",
        "На автомагистрали «укреплённая обочина», «полоса для аварийной остановки». Не «твёрдое плечо»."
    ),
    idiom!(
        "high street",
        r"(?i)\b(?:the\s+)?high\s+street\b",
        "uk_usage",
        "«главная улица / торговый центр города»; не «высокая улица»."
    ),
    idiom!(
        "jobsworth",
        r"(?i)\bjobsworths?\b",
        "uk_usage",
        "Брит. «Буквоед, формалист: „не положено“». Не «работник по стоимости»."
    ),
    idiom!(
        "jump the queue",
        r"(?i)\b(?:jump|jumps|jumped|jumping|join|stand\s+in|wait\s+in|form)\s+(?:a|the)\s+queue\b",
        "uk_usage",
        "Британизм: «очередь» (jump the queue — «влезть без очереди»). Не путать с «хвост» или IT-очередью."
    ),
    idiom!(
        "jumper / trainers",
        r"(?i)\b(?:(?:woolly|knitted|thick|school)\s+jumper|(?:pair\s+of\s+)?trainers)\b",
        "uk_usage",
        "Брит. jumper — свитер, trainers — кроссовки. Не «прыгун» и не «тренеры»."
    ),
    idiom!(
        "keep your hair on",
        r"(?i)\bkeep\s+(?:your|one['’]s|his|her)\s+hair\s+on\b",
        "uk_usage",
        "«не кипятись / спокойно»; не «держи волосы на»."
    ),
    idiom!(
        "knackered",
        r"(?i)\bknackered\b",
        "uk_usage",
        "Британизм: «выжат как лимон / вусмерть устал / еле ноги волочит» (о вещи — «убитый/раздолбанный»)."
    ),
    idiom!(
        "knock someone up",
        r"(?i)\bknock(?:s|ed|ing)?\s+(?:someone|somebody|him|her|them|me|us)\s+up\b",
        "uk_usage",
        "«разбудить (UK); не „обрюхатить“ (US)»; не «поднять вверх»."
    ),
    idiom!(
        "lorry / artic",
        r"(?i)\b(?:lorry|lorries|artic|artics)\b",
        "uk_usage",
        "Брит. «Грузовик»; artic — фура с прицепом. Не оставлять «лорри» без нужды."
    ),
    idiom!(
        "lost the plot",
        r"(?i)\b(?:lose|loses|lost|losing)\s+the\s+plot\b",
        "uk_usage",
        "Британизм: «слететь с катушек / сбрендить / потерять нить происходящего». Не «потерять сюжет»."
    ),
    idiom!(
        "made redundant / garden leave",
        r"(?i)\b(?:made\s+redundant|redundancy\s+package|garden\s+leave)\b",
        "uk_usage",
        "Брит. «Попал под сокращение»; garden leave — отстранение с сохранением зарплаты. Не «излишний»."
    ),
    idiom!(
        "make a dog's dinner of",
        r"(?i)\b(?:make|makes|making|made)\s+a\s+dog['’]s\s+(?:dinner|breakfast)\s+of\b",
        "uk_usage",
        "О плохо сделанной работе — «напортачить», «всё испортить». Не «приготовить собаке ужин»."
    ),
    idiom!(
        "not my cup of tea",
        r"(?i)\b(?:not\s+)?(?:my|your|his|her|their|our|everyone['’]s)\s+cup\s+of\s+tea\b",
        "uk_usage",
        "Брит. идиома: «не в моём вкусе / не моё / не по мне». Не «не моя чашка чая»."
    ),
    idiom!(
        "off-licence",
        r"(?i)\boff(?:[-‐‑]|\s+)licen[cs]es?\b",
        "uk_usage",
        "В Британии «винный магазин», где продают спиртное навынос. В законе возможна сама лицензия. Не «без лицензии»."
    ),
    idiom!(
        "on the blink",
        r"(?i)\bon\s+the\s+blink\b",
        "uk_usage",
        "Разг. идиома: «барахлит / глючит / сбоит / на ладан дышит» (о технике). Не «на моргании»."
    ),
    idiom!(
        "on the pull",
        r"(?i)\b(?:out|went|goes|going)\s+on\s+the\s+pull\b",
        "uk_usage",
        "Брит. сленг: в поисках пары на вечер, «на охоте»."
    ),
    idiom!(
        "over-egg the pudding",
        r"(?i)\bover[-\s]?egg(?:s|ed|ing)?\s+the\s+pudding\b",
        "uk_usage",
        "Переборщить, перестараться."
    ),
    idiom!(
        "pear-shaped",
        r"(?i)\b(?:go|goes|went|gone|going|turn|turns|turned|turning)\s+pear[-\s]+shaped\b",
        "uk_usage",
        "Британизм: «пойти наперекосяк / кувырком / прахом». Не «стать грушевидным»."
    ),
    idiom!(
        "pop your clogs",
        r"(?i)\b(?:pop|pops|popped|popping)\s+(?:one['’]s|his|her|their|my|your|our)\s+clogs\b",
        "uk_usage",
        "Брит. сленг: «отбросить коньки / сыграть в ящик / склеить ласты». Не «лопнуть башмаки»."
    ),
    idiom!(
        "pub crawl",
        r"(?i)\bpub\s+crawl\b",
        "uk_usage",
        "«тур по пабам»; не «ползание по пабам»."
    ),
    idiom!(
        "public school",
        r"(?i)\bpublic(?:[-‐‑]|\s+)schools?\b",
        "uk_usage",
        "В Англии часто «привилегированная частная школа», в США «государственная школа». Не выбирайте по одному слову public."
    ),
    idiom!(
        "quid",
        r"(?i)\b(?:(?:[0-9]+|few|couple|ten|twenty|fifty|hundred|thousand)\s+quid|quids)\b",
        "uk_usage",
        "Брит. «Фунт стерлингов», во мн. ч. без -s. Не «жвачка, табак»."
    ),
    idiom!(
        "ring someone up",
        r"(?i)\b(?:ring|rings|rang|rung|ringing)\s+(?:me|you|her|him|us|them|mum|dad|someone|somebody|the\s+office|the\s+police)\s+up\b",
        "uk_usage",
        "В британском диалоге «позвонить», «набрать номер». У кассы возможен смысл «пробить покупку», не «прозвенеть»."
    ),
    idiom!(
        "round the bend",
        r"(?i)\b(?:(?:go|goes|went|gone|going|drive|drives|drove|driven|driving)\s+(?:(?:[a-z'’]+\s+){1,2})?)?(?:a)?round\s+the\s+(?:bend|twist)\b",
        "uk_usage",
        "Британизм: «рехнуться / свихнуться / довести до белого каления». Не «за поворотом»."
    ),
    idiom!(
        "sent to Coventry",
        r"(?i)\b(?:send|sends|sent|sending)\s+(?:[a-z'’-]+\s+){1,2}to\s+Coventry\b",
        "uk_usage",
        "Объявить бойкот. Если не поездка в город — не переводить «в Ковентри»."
    ),
    idiom!(
        "shambles / omnishambles",
        r"(?i)\b(?:shambles|omnishambles)\b",
        "uk_usage",
        "Брит. «Полный бардак, развал». Не «скотобойня» (устаревшее)."
    ),
    idiom!(
        "skint",
        r"(?i)\b(?:(?:I['’]m|am|was|flat|totally|bit)\s+skint)\b",
        "uk_usage",
        "На мели, без гроша."
    ),
    idiom!(
        "skive off",
        r"(?i)\bskiv(?:e|es|ed|ing)\s+off\b",
        "uk_usage",
        "Отлынивать, прогуливать, «филонить»."
    ),
    idiom!(
        "sod's law",
        r"(?i)\bsod['’]s\s+law\b",
        "uk_usage",
        "Британизм: «закон подлости / закон бутерброда» (аналог закона Мерфи). Не «закон дёрна»."
    ),
    idiom!(
        "spanner in the works",
        r"(?i)\bspanner\s+in\s+the\s+works\b",
        "uk_usage",
        "Брит. идиома: «вставить палки в колёса / спутать все карты» (US: wrench). Не «гаечный ключ в делах»."
    ),
    idiom!(
        "spend a penny",
        r"(?i)\b(?:spend|spends|spent|spending)\s+a\s+penny\b",
        "uk_usage",
        "Брит. эвфемизм: «отлучиться в уборную / сбегать по нужде». Не «потратить пенни»!"
    ),
    idiom!(
        "stiff upper lip",
        r"(?i)\bstiff\s+upper\s+lip\b",
        "uk_usage",
        "Брит. идиома: «невозмутимость / самообладание / держать лицо в беде». Не «жёсткая верхняя губа»."
    ),
    idiom!(
        "stone's throw",
        r"(?i)\bstone['’]s\s+throw\b",
        "uk_usage",
        "Брит./общ. идиома: «рукой подать / в двух шагах / под боком». Не «на расстоянии броска камня»."
    ),
    idiom!(
        "storm in a teacup",
        r"(?i)\bstorm\s+in\s+a\s+tea\s*cup\b",
        "uk_usage",
        "Брит. идиома: «буря в стакане воды / много шума из ничего». Не «шторм в чайной чашке»."
    ),
    idiom!(
        "take the biscuit",
        r"(?i)\b(?:take|takes|took)\s+the\s+biscuit\b",
        "uk_usage",
        "Это уж ни в какие ворота; превзойти всё (о наглости)."
    ),
    idiom!(
        "taking the piss",
        r"(?i)\b(?:take|takes|took|taken|taking)\s+the\s+(?:piss|mickey|mick)\b",
        "uk_usage",
        "Британизм: «издеваться / подкалывать / гнать пургу / наглеть». Не переводить буквально!"
    ),
    idiom!(
        "terraced house",
        r"(?i)\bterraced\s+houses?\b",
        "uk_usage",
        "«Дом в ряду домов с общими стенами», «таунхаус» по эпохе. Не «дом с террасой»."
    ),
    idiom!(
        "the full monty",
        r"(?i)\bthe\s+full\s+monty\b",
        "uk_usage",
        "Брит. «Полный набор, всё до конца». Не «полный Монти»."
    ),
    idiom!(
        "thin end of the wedge",
        r"(?i)\bthin\s+end\s+of\s+the\s+wedge\b",
        "uk_usage",
        "Брит. «Первый шаг к худшему». Лучше «начало опасной тенденции», не «тонкий конец клина»."
    ),
    idiom!(
        "throw a sickie",
        r"(?i)\b(?:throw|throws|throwing|threw)\s+a\s+sickie\b",
        "uk_usage",
        "«взять больничный, притворившись больным»; не «бросить больного»."
    ),
    idiom!(
        "throw a wobbly",
        r"(?i)\b(?:throw|throws|threw|thrown|throwing)\s+a\s+wobbly\b",
        "uk_usage",
        "«Устроить истерику», «выйти из себя». Тон насмешливый. Wobbly тут не значит, что человек шатается."
    ),
    idiom!(
        "ticking all the boxes",
        r"(?i)\b(?:tick|ticks|ticked|ticking)\s+(?:all\s+)?the\s+(?:right\s+)?boxes\b",
        "uk_usage",
        "Брит. идиома: «отвечать всем требованиям / попадать в точку» (или формально «для галочки»). Не «ставить галочки в коробках»."
    ),
    idiom!(
        "torch (UK)",
        r"(?i)\b(?:shine|shone|switch\s+on|wave|point|grab)\s+(?:the|a|his|her|their)\s+torch\b",
        "uk_usage",
        "Брит. «Фонарик». Не «факел», кроме олимпийского."
    ),
    idiom!(
        "TV/car aerial",
        r"(?i)\b(?:tv|television|roof|rooftop|car|radio|dish|metal)\s+aerials?\b",
        "uk_usage",
        "Британизм: «антенна» (телевизионная, автомобильная). Не «воздушный»!"
    ),
    idiom!(
        "UK first floor",
        r"(?i)\b(?:on\s+the|up\s+to\s+the|down\s+to\s+the|from\s+the)\s+first\s+floor\b",
        "uk_usage",
        "Ловушка UK/US: в Британии first floor — «второй этаж» (наземный — ground floor). Проверьте сеттинг!"
    ),
    idiom!(
        "utterly gobsmacked",
        r"(?i)\b(?:(?:am|is|are|was|were|be|been|i['’]m|he['’]s|she['’]s|we['’]re|they['’]re|left|looked|felt|seemed|quite|so|really|totally|absolutely|utterly|completely)\s+gobsmacked|gobsmacked\s+(?:by|at|when|to|that))\b",
        "uk_usage",
        "От изумления «обалдел», «у меня челюсть отвисла». Не «получил по губам»."
    ),
    idiom!(
        "windscreen / indicator",
        r"(?i)\b(?:windscreen|(?:left|right|rear)\s+indicator)s?\b",
        "uk_usage",
        "Брит. windscreen — лобовое стекло; indicator — поворотник. Не «индикатор»."
    ),
    idiom!(
        "wool jumper",
        r"(?i)\b(?:wool|woollen|woolen|knitted|thick|cable[-\s]+knit|school|cashmere|baggy|christmas)\s+jumpers?\b",
        "uk_usage",
        "Британизм: «свитер / джемпер / пуловер». Не «прыгун»!"
    ),
    idiom!(
        "zebra crossing",
        r"(?i)\bzebra\s+crossings?\b",
        "uk_usage",
        "«Пешеходный переход», в разговоре «зебра». Не «место перехода зебр», если действие на британской улице."
    ),
    // --- loan_phrase ---
    idiom!(
        "a priori",
        r"(?i)\ba\s+priori\b",
        "loan_phrase",
        "«априори / заранее, до опыта»; не «к первому»."
    ),
    idiom!(
        "ad hoc",
        r"(?i)\bad\s+hoc\b",
        "loan_phrase",
        "Латинизм: «на скорую руку / специально для этого случая / временный / ситуативный». Не оставляйте латиницей."
    ),
    idiom!(
        "ad hominem",
        r"(?i)\bad\s+hominem\b",
        "loan_phrase",
        "«Переход на личности». Не «к человеку» буквально."
    ),
    idiom!(
        "ad infinitum",
        r"(?i)\bad\s+infinitum\b",
        "loan_phrase",
        "«до бесконечности / без конца»; не «к бесконечному»."
    ),
    idiom!(
        "ad nauseam",
        r"(?i)\bad\s+nauseam\b",
        "loan_phrase",
        "Латинизм: «до тошноты / до посинения / без конца». Не оставляйте без перевода."
    ),
    idiom!(
        "alma mater",
        r"(?i)\balma\s+mater\b",
        "loan_phrase",
        "«альма-матер, родной университет»; не «кормящая мать»."
    ),
    idiom!(
        "alter ego",
        r"(?i)\balter\s+egos?\b",
        "loan_phrase",
        "Латинизм: «альтер эго / второе «я» / двойник». В русском пишется раздельно, без дефиса."
    ),
    idiom!(
        "annus horribilis",
        r"(?i)\bannus\s+horribilis\b",
        "loan_phrase",
        "«ужасный год» (Елизавета II); не «горизонтальный год»."
    ),
    idiom!(
        "au courant",
        r"(?i)\bau\s+courant\b",
        "loan_phrase",
        "«в курсе / в духе времени»; не «на течении»."
    ),
    idiom!(
        "billet-doux",
        r"(?i)\bbillet[- ]doux\b",
        "loan_phrase",
        "«любовная записка»; не «сладкий билет»."
    ),
    idiom!(
        "bon mot",
        r"(?i)\bbons?\s+mots?\b",
        "loan_phrase",
        "Франц.: «острота / меткое словцо / афоризм». Не «хорошее слово»."
    ),
    idiom!(
        "bona fide",
        r"(?i)\bbona\s+fide\b",
        "loan_phrase",
        "Латинизм: «подлинный / настоящий / добросовестный / самый что ни на есть». Не «бона фиде»."
    ),
    idiom!(
        "bête noire",
        r"(?i)\bb[eê]te\s+noire\b",
        "loan_phrase",
        "Франц.: «кошмар / пугало / заклятый враг / предмет ненависти». Не «чёрный зверь»!"
    ),
    idiom!(
        "c'est la vie",
        r"(?i)\bc['’]est\s+la\s+vie\b",
        "loan_phrase",
        "«такова жизнь / ничего не поделаешь»; не переводить «это жизнь»."
    ),
    idiom!(
        "carpe diem",
        r"(?i)\bcarpe\s+diem\b",
        "loan_phrase",
        "Латинизм (Гораций): «лови момент / живи сегодняшним днём». Не «поймай день»."
    ),
    idiom!(
        "carte blanche",
        r"(?i)\bcarte\s+blanche\b",
        "loan_phrase",
        "Франц.: «карт-бланш / полная свобода действий / развязанные руки». Не «белая карта»."
    ),
    idiom!(
        "casus belli",
        r"(?i)\bcasus\s+belli\b",
        "loan_phrase",
        "«Повод к войне». Не «случай Белли»."
    ),
    idiom!(
        "cause célèbre",
        r"(?i)\bcause\s+c[ée]l[èe]bre\b",
        "loan_phrase",
        "«громкое дело / знаменитый процесс»; не «знаменитая причина»."
    ),
    idiom!(
        "caveat emptor",
        r"(?i)\bcaveat\s+emptor\b",
        "loan_phrase",
        "Латинизм: «покупатель, будь бдителен / на свой страх и риск». Переводите смысл в живом тексте."
    ),
    idiom!(
        "cherchez la femme",
        r"(?i)\bcherchez\s+la\s+femme\b",
        "loan_phrase",
        "«ищите женщину»; не «искать женщину»."
    ),
    idiom!(
        "corpus delicti",
        r"(?i)\bcorpus\s+delicti\b",
        "loan_phrase",
        "«Состав преступления; тело как доказательство убийства». Не «труп преступления»."
    ),
    idiom!(
        "coup de foudre",
        r"(?i)\bcoup\s+de\s+foudre\b",
        "loan_phrase",
        "«любовь с первого взгляда»; не «удар молнии» (калька)."
    ),
    idiom!(
        "cri de cœur",
        r"(?i)\bcri\s+de\s+c(?:œ|oe)ur\b",
        "loan_phrase",
        "«крик души»; не «крик сердца» (калька)."
    ),
    idiom!(
        "cui bono",
        r"(?i)\bcui\s+bono\b",
        "loan_phrase",
        "Латинизм: «кому выгодно? / ищи, кому это на руку». Переводите по смыслу или давайте пояснение."
    ),
    idiom!(
        "de facto",
        r"(?i)\bde\s+facto\b",
        "loan_phrase",
        "Фактически, на деле."
    ),
    idiom!(
        "doppelgänger",
        r"(?i)\bdoppelg[aä]ngers?\b",
        "loan_phrase",
        "Немецк.: «двойник / зловещий двойник» («доппельгангер» уместно лишь в мистике/хорроре)."
    ),
    idiom!(
        "double entendre",
        r"(?i)\bdouble\s+entendre\b",
        "loan_phrase",
        "«двусмысленность / игра слов»; не «двойное понимание»."
    ),
    idiom!(
        "déjà vu",
        r"(?i)\bd[eé]j[aà]\s+vu\b",
        "loan_phrase",
        "Франц.: «дежавю» (в русском слитно, без дефиса) или «чувство уже виденного»."
    ),
    idiom!(
        "eminence grise",
        r"(?i)\b[ée]minence\s+grise\b",
        "loan_phrase",
        "Серый кардинал. Не «серое преосвященство»."
    ),
    idiom!(
        "en masse",
        r"(?i)\ben\s+masse\b",
        "loan_phrase",
        "Франц.: «массово / скопом / всей толпой / поголовно». Не «в массе»."
    ),
    idiom!(
        "en route",
        r"(?i)\ben\s+route\b",
        "loan_phrase",
        "«по пути / в дороге»; не «на маршруте» (канц.)."
    ),
    idiom!(
        "enfant terrible",
        r"(?i)\b(?:enfant\s+terrible|enfants\s+terribles)\b",
        "loan_phrase",
        "О взрослом провокаторе — «возмутитель спокойствия», «несносное дитя». Не обязательно речь об ужасном ребёнке."
    ),
    idiom!(
        "esprit d'escalier",
        r"(?i)\besprit\s+d['’]escalier\b",
        "loan_phrase",
        "«Остроумие на лестнице»: меткий ответ приходит слишком поздно. Не «дух лестницы»."
    ),
    idiom!(
        "esprit de corps",
        r"(?i)\besprit\s+de\s+corps\b",
        "loan_phrase",
        "Франц.: «корпоративный дух / боевое братство / чувство локтя». Не «дух тела»!"
    ),
    idiom!(
        "faux pas",
        r"(?i)\bfaux\s+pas\b",
        "loan_phrase",
        "Франц.: «бестактность / промах / оплошность / конфуз». Не «ложный шаг»."
    ),
    idiom!(
        "femme fatale",
        r"(?i)\bfemmes?\s+fatales?\b",
        "loan_phrase",
        "«Роковая женщина». Не «фатальная женщина»."
    ),
    idiom!(
        "fin de siècle",
        r"(?i)\bfin\s+de\s+si[èe]cle\b",
        "loan_phrase",
        "«конец века / декадентство рубежа XIX–XX вв.»; не «конец цикла»."
    ),
    idiom!(
        "grand guignol",
        r"(?i)\bgrand\s+guignol\b",
        "loan_phrase",
        "«Балаган ужасов, кровавое зрелище». Не «великий Гиньоль» как имя."
    ),
    idiom!(
        "habeas corpus",
        r"(?i)\bhabeas\s+corpus\b",
        "loan_phrase",
        "«приказ о доставлении арестованного в суд»; не переводить буквально."
    ),
    idiom!(
        "hic sunt dracones",
        r"(?i)\bhic\s+sunt\s+dracones\b",
        "loan_phrase",
        "«здесь водятся драконы / terra incognita»; не «здесь драконы»."
    ),
    idiom!(
        "hoi polloi",
        r"(?i)\bhoi\s+polloi\b",
        "loan_phrase",
        "«Простонародье, чернь» — НЕ элита. Частая ошибка «избранные»."
    ),
    idiom!(
        "idée fixe",
        r"(?i)\bid[ée]es?\s+fixes?\b",
        "loan_phrase",
        "«Навязчивая идея, пунктик». Не «фиксированная идея»."
    ),
    idiom!(
        "in extremis",
        r"(?i)\bin\s+extremis\b",
        "loan_phrase",
        "О человеке «при смерти», о решении «в крайнем случае». Не «в экстремальных условиях», если герой уже на смертном одре."
    ),
    idiom!(
        "in loco parentis",
        r"(?i)\bin\s+loco\s+parentis\b",
        "loan_phrase",
        "«Вместо родителей, на правах опекуна». Не «в месте родителя»."
    ),
    idiom!(
        "in medias res",
        r"(?i)\bin\s+medias?\s+res\b",
        "loan_phrase",
        "Латинизм: «сразу в гущу событий / с места в карьер / без раскачки». Не «в середине вещей»."
    ),
    idiom!(
        "in situ",
        r"(?i)\bin\s+situ\b",
        "loan_phrase",
        "«на месте / в естественных условиях»; не «в ситуации»."
    ),
    idiom!(
        "in vino veritas",
        r"(?i)\bin\s+vino\s+veritas\b",
        "loan_phrase",
        "«истина в вине»; не «в вине правда»."
    ),
    idiom!(
        "ipso facto",
        r"(?i)\bipso\s+facto\b",
        "loan_phrase",
        "«в силу самого факта / тем самым»; не «сам по факту»."
    ),
    idiom!(
        "je ne sais quoi",
        r"(?i)\bje\s+ne\s+sais\s+quoi\b",
        "loan_phrase",
        "Франц.: «неуловимое очарование / изюминка / нечто особенное». Не буквально «я не знаю что»."
    ),
    idiom!(
        "joie de vivre",
        r"(?i)\bjoie\s+de\s+vivre\b",
        "loan_phrase",
        "«радость жизни / жизнелюбие»; не «радость жить»."
    ),
    idiom!(
        "laissez-faire",
        r"(?i)\blaissez[-\s]+faire\b",
        "loan_phrase",
        "Франц.: «невмешательство / попустительство / свободный рынок (без регуляции)». Уточняйте по контексту."
    ),
    idiom!(
        "lèse-majesté",
        r"(?i)\bl[èe]se[- ]majest[ée]\b",
        "loan_phrase",
        "«оскорбление величества / неуважение к власти»; не «поражённое величие»."
    ),
    idiom!(
        "magnum opus",
        r"(?i)\bmagnum\s+opus\b",
        "loan_phrase",
        "«главный труд / шедевр»; не «большая работа»."
    ),
    idiom!(
        "mea culpa",
        r"(?i)\bmea\s+culpa\b",
        "loan_phrase",
        "Признание «моя вина», «грешен». В иронической реплике не превращайте покаяние в официальное извинение."
    ),
    idiom!(
        "memento mori",
        r"(?i)\bmemento\s+mori\b",
        "loan_phrase",
        "Латинизм: «помни о смерти / напоминание о бренности». В прозе допустимо «мементо мори» или перевод."
    ),
    idiom!(
        "mise en scène",
        r"(?i)\bmise\s+en\s+sc[èe]ne\b",
        "loan_phrase",
        "«Постановка, обстановка, инсценировка»; в кино — мизансцена. Не «мизансцена» вне театра."
    ),
    idiom!(
        "mutatis mutandis",
        r"(?i)\bmutatis\s+mutandis\b",
        "loan_phrase",
        "«с соответствующими поправками / с поправкой на»; не «изменив изменяемое»."
    ),
    idiom!(
        "noblesse oblige",
        r"(?i)\bnoblesse\s+oblige\b",
        "loan_phrase",
        "Франц.: «положение обязывает / честь обязывает». Переводите устойчивой русской формулой."
    ),
    idiom!(
        "nom de plume",
        r"(?i)\bnom\s+de\s+plume\b",
        "loan_phrase",
        "«литературный псевдоним»; не «имя пера»."
    ),
    idiom!(
        "nouveau riche",
        r"(?i)\bnouveau\s+riche\b",
        "loan_phrase",
        "«нувориш / выскочка-богатей»; не «новый богатый»."
    ),
    idiom!(
        "o tempora o mores",
        r"(?i)\bo\s+tempora[,\s]+o\s+mores\b",
        "loan_phrase",
        "«о времена, о нравы!» (Цицерон); не «о времена и обычаи»."
    ),
    idiom!(
        "omertà",
        r"(?i)\bomert[àa]\b",
        "loan_phrase",
        "Мафиозный обет молчания, «омерта». Не сводить к простому «молчанию»."
    ),
    idiom!(
        "per se",
        r"(?i)\bper\s+se\b",
        "loan_phrase",
        "«Сам по себе», «как таковой». Отделяет явление от сопутствующих условий. Не «лично»."
    ),
    idiom!(
        "persona non grata",
        r"(?i)\bpersona\s+non\s+grata\b",
        "loan_phrase",
        "Латинизм: «персона нон грата / нежелательное лицо». В русском пишется кириллицей, без дефисов."
    ),
    idiom!(
        "pièce de résistance",
        r"(?i)\bpi[èe]ce\s+de\s+r[ée]sistance\b",
        "loan_phrase",
        "«гвоздь программы / главное блюдо»; не «кусок сопротивления»."
    ),
    idiom!(
        "post mortem",
        r"(?i)\bpost[-\s]mortems?\b",
        "loan_phrase",
        "«Вскрытие»; в бизнесе — «разбор полётов». Не «посмертный» без контекста."
    ),
    idiom!(
        "prima donna",
        r"(?i)\bprima\s+donnas?\b",
        "loan_phrase",
        "«примадонна / капризная звезда»; не «первая женщина»."
    ),
    idiom!(
        "prima facie",
        r"(?i)\bprima\s+facie\b",
        "loan_phrase",
        "«На первый взгляд», «по предварительной оценке». В рассуждении это исходное впечатление, не окончательный вывод."
    ),
    idiom!(
        "pro bono",
        r"(?i)\bpro\s+bono\b",
        "loan_phrase",
        "«безвозмездно / на общественных началах»; не «за добро»."
    ),
    idiom!(
        "raison d'être",
        r"(?i)\braison\s+d['’][eê]tre\b",
        "loan_phrase",
        "Франц.: «смысл существования / главное предназначение». Не калькируйте «причина быть»."
    ),
    idiom!(
        "reductio ad absurdum",
        r"(?i)\breductio\s+ad\s+absurdum\b",
        "loan_phrase",
        "«сведение к абсурду / доведение до абсурда»; не «редукция к абсурду»."
    ),
    idiom!(
        "rigor / livor mortis",
        r"(?i)\b(?:rigor|livor|algor)\s+mortis\b",
        "loan_phrase",
        "«Трупное окоченение»; livor — пятна, algor — охлаждение. Не «строгость смерти»."
    ),
    idiom!(
        "roman à clef",
        r"(?i)\broman\s+[àa]\s+clef\b",
        "loan_phrase",
        "«Роман с ключом»: реальные люди под вымышленными именами. Не «роман в ключе»."
    ),
    idiom!(
        "sang-froid",
        r"(?i)\bsang[-\s]froid\b",
        "loan_phrase",
        "«Хладнокровие, выдержка». Не «санг-фруа» и не «холодная кровь»."
    ),
    idiom!(
        "schadenfreude",
        r"(?i)\bschadenfreude\b",
        "loan_phrase",
        "Немецк.: «злорадство». В русском есть точное родное слово — не транслитерируйте «шаденфройде»!"
    ),
    idiom!(
        "sine qua non",
        r"(?i)\b(?:conditio\s+|condicio\s+)?sine\s+qua\s+non\b",
        "loan_phrase",
        "«Непременное условие», «без этого никак». Не просто важное обстоятельство — без него результат невозможен."
    ),
    idiom!(
        "status quo",
        r"(?i)\bstatus\s+quo\b",
        "loan_phrase",
        "Латинизм: «статус-кво / нынешнее положение дел / сложившийся порядок». Не оставлять латиницей без нужды."
    ),
    idiom!(
        "sub rosa",
        r"(?i)\bsub\s+rosa\b",
        "loan_phrase",
        "«По секрету», «тайно». Не «под розой», если автор не обыгрывает эмблему молчания."
    ),
    idiom!(
        "sui generis",
        r"(?i)\bsui\s+generis\b",
        "loan_phrase",
        "«Единственный в своём роде, особняком». Не «своего генезиса»."
    ),
    idiom!(
        "tête-à-tête",
        r"(?i)\bt[eê]te(?:[-‐‑]|\s+)[aà](?:[-‐‑]|\s+)t[eê]tes?\b",
        "loan_phrase",
        "«С глазу на глаз», «разговор наедине». Не «голова к голове». В светской прозе возможно «тет-а-тет»."
    ),
    idiom!(
        "zeitgeist",
        r"(?i)\bzeitgeist\b",
        "loan_phrase",
        "Немецк.: «дух времени / веяние эпохи». Избегайте тяжёлого «цайтгайст» вне философии."
    ),
    // --- scifi_term ---
    idiom!(
        "acceleration couch",
        r"(?i)\b(?:acceleration|crash|contour)\s+couch(?:es)?\b",
        "scifi_term",
        "«Ложемент, противоперегрузочное кресло». Не «диван ускорения»."
    ),
    idiom!(
        "accretion disk",
        r"(?i)\baccretion\s+dis[ck]s?\b",
        "scifi_term",
        "«Аккреционный диск» из вещества, падающего на массивное тело. Не «диск накопителя»."
    ),
    idiom!(
        "ansible",
        r"(?i)\bansibles?\b",
        "scifi_term",
        "«Ансибл» — мгновенная связь (Ле Гуин). Термин сохранить, пояснить при первом упоминании."
    ),
    idiom!(
        "antimatter containment",
        r"(?i)\bantimatter\s+containment\b",
        "scifi_term",
        "«удержание антиматерии / магнитная ловушка»; не «сдерживание антиматерии»."
    ),
    idiom!(
        "atmospheric reentry",
        r"(?i)\b(?:atmospheric\s+re(?:[-‐‑]|\s+)?entry|re(?:[-‐‑]|\s+)?entry\s+(?:vehicles?|capsules?|heating|angles?|speeds?|trajector(?:y|ies))|re(?:[-‐‑]|\s+)?ent(?:er|ers|ered|ering)\s+(?:the\s+)?atmosphere)\b",
        "scifi_term",
        "О корабле «вход в атмосферу», reentry capsule — «спускаемый аппарат». Не «повторный вход», если это первое возвращение."
    ),
    idiom!(
        "attitude control",
        r"(?i)\battitude(?:[-‐‑–]|\s+)(?:control|thrusters?|jets?|adjustment|stabili[sz]ation)\b",
        "scifi_term",
        "«Управление ориентацией», у thrusters — «двигатели ориентации». Не путайте attitude с altitude, высотой."
    ),
    idiom!(
        "attitude/RCS thruster",
        r"(?i)\b(?:rcs|attitude|maneuvering|manoeuvring|vernier|ion|main|braking|cold[-\s]+gas)\s+thrusters?\b",
        "scifi_term",
        "Космонавтика: «маневровый двигатель / двигатель ориентации / подруливающий движок». Не «толкатель»!"
    ),
    idiom!(
        "black hole",
        r"(?i)\bblack\s+holes?\b",
        "scifi_term",
        "«чёрная дыра»; не «чёрная яма»."
    ),
    idiom!(
        "bulk freighter",
        r"(?i)\bbulk\s+(?:freighters?|carriers?|haulers?|transports?)\b",
        "scifi_term",
        "Флот/НФ: «балкер / сухогруз / тяжёлый рудовоз/грузовоз». Не «объёмный фрахтовщик»."
    ),
    idiom!(
        "cargo manifest",
        r"(?i)\b(?:cargo|ship['’]s|flight|shipping)\s+manifests?\b",
        "scifi_term",
        "«Грузовая ведомость, опись». Не «манифест»."
    ),
    idiom!(
        "CO2 scrubber",
        r"(?i)\b(?:co2|carbon\s+dioxide|air|atmosphere|lithium)\s+scrubbers?\b",
        "scifi_term",
        "«Поглотитель CO₂, узел регенерации воздуха». Не «скруббер» без пояснения."
    ),
    idiom!(
        "cockpit/forest canopy",
        r"(?i)\b(?:cockpit|fighter|glass|transparent|shattered|armored|armoured|forest|jungle|tree)\s+canop(?:y|ies)\b",
        "scifi_term",
        "Авиа/НФ: «фонарь кабины» (у леса — «полог леса / кроны»). Не «навес» и не «балдахин»!"
    ),
    idiom!(
        "cold sleep",
        r"(?i)\bcold[-\s]+sleep\b",
        "scifi_term",
        "НФ: «анабиоз / криосон / гибернация». Не буквально «холодный сон»."
    ),
    idiom!(
        "containment field",
        r"(?i)\bcontainment\s+fields?\b",
        "scifi_term",
        "«удерживающее/защитное поле»; не «поле сдерживания»."
    ),
    idiom!(
        "core breach",
        r"(?i)\b(?:reactor\s+)?core\s+breach\b",
        "scifi_term",
        "«разгерметизация/пробой активной зоны»; не «нарушение ядра»."
    ),
    idiom!(
        "cryosleep",
        r"(?i)\bcryo[-\s]*(?:sleep|stasis|pods?|chambers?|tubes?)\b",
        "scifi_term",
        "НФ: «криосон / криостаз / криокапсула / анабиозная камера». Сохраняйте единообразие терминов в книге."
    ),
    idiom!(
        "dead reckoning",
        r"(?i)\bdead\s+reckoning\b",
        "scifi_term",
        "«Счисление пути» — навигация без внешних ориентиров. Не «мёртвый расчёт»."
    ),
    idiom!(
        "deflector shield",
        r"(?i)\bdeflector\s+shields?\b",
        "scifi_term",
        "«защитный/отражающий щит»; не «щит-дефлектор» без нужды."
    ),
    idiom!(
        "delta-v",
        r"(?i)\bdelta[-\s]*v\b",
        "scifi_term",
        "Космонавтика: «дельта-v / характеристическая скорость / запас приращения скорости». Не «дельта-пять»!"
    ),
    idiom!(
        "derelict ship",
        r"(?i)\bderelict\s+(?:ships?|vessels?|stations?|hulks?|craft|freighters?|wrecks?|probes?|habitats?)\b",
        "scifi_term",
        "НФ/море: «покинутый / заброшенный / дрейфующий мёртвым грузом корабль». Не «бродяга/бомж»!"
    ),
    idiom!(
        "dirtside / belter",
        r"(?i)\b(?:dirtside|belter)s?\b",
        "scifi_term",
        "dirtside — «на поверхности планеты»; belter — «житель Пояса». Не «грязная сторона»."
    ),
    idiom!(
        "docking bay",
        r"(?i)\bdocking\s+bays?\b",
        "scifi_term",
        "«стыковочный отсек/док»; не «залив стыковки»."
    ),
    idiom!(
        "Dyson sphere/swarm",
        r"(?i)\bdyson\s+(?:sphere|swarm|ring|shell|bubble)s?\b",
        "scifi_term",
        "Астрофизика/НФ: «сфера / рой Дайсона» (мегаструктура вокруг звезды). Не путать с пылесосом."
    ),
    idiom!(
        "escape pod",
        r"(?i)\bescape\s+pods?\b",
        "scifi_term",
        "«спасательная капсула/шлюпка»; не «капсула побега»."
    ),
    idiom!(
        "escape velocity",
        r"(?i)\bescape\s+(?:velocit(?:y|ies)|speeds?)\b",
        "scifi_term",
        "«Скорость убегания», для планеты «вторая космическая». Не «скорость побега» и не скорость на круговой орбите."
    ),
    idiom!(
        "EVA (spacewalk)",
        r"(?i)\b(?:eva\s+(?:suit|pack|tether|hatch|airlock|mission|ops|prep|walk)|(?:on|conduct|perform|do)\s+an?\s+eva)\b",
        "scifi_term",
        "Космонавтика: «выход в открытый космос / ВКД / скафандр для ВКД». Не женское имя «Ева»!"
    ),
    idiom!(
        "event horizon",
        r"(?i)\bevent\s+horizons?\b",
        "scifi_term",
        "Астрофизика/НФ: «горизонт событий» (граница чёрной дыры). Не «горизонт происшествий»."
    ),
    idiom!(
        "exoplanet",
        r"(?i)\bexoplanets?\b",
        "scifi_term",
        "«экзопланета (вне Солнечной системы)»; не «бывшая планета»."
    ),
    idiom!(
        "explosive decompression",
        r"(?i)\b(?:explosive|rapid|uncontrolled|sudden)\s+decompression\b",
        "scifi_term",
        "Космос/авиа: «взрывная / стремительная разгерметизация». Не «взрывная декомпрессия»."
    ),
    idiom!(
        "FTL / faster-than-light",
        r"(?i)\b(?:FTL|faster[- ]than[- ]light)\b",
        "scifi_term",
        "«быстрее света / сверхсветовой»; не «быстрее, чем лёгкий»."
    ),
    idiom!(
        "fusion drive",
        r"(?i)\bfusion\s+(?:drive|ramjet|reactor|torch)\b",
        "scifi_term",
        "«термоядерный двигатель/реактор»; не «двигатель плавки»."
    ),
    idiom!(
        "generation ship",
        r"(?i)\bgeneration\s+(?:ships?|vessels?|arks?|starships?)\b",
        "scifi_term",
        "НФ: «корабль поколений / звездолёт-ковчег». Не «корабль генерации»."
    ),
    idiom!(
        "gimbal lock",
        r"(?i)\bgimbal(?:led)?\s+(?:lock|mount|ring)s?\b",
        "scifi_term",
        "«Шарнирный подвес»; gimbal lock — складывание рамок, потеря степени свободы. Не «замок гимбала»."
    ),
    idiom!(
        "gravity well",
        r"(?i)\bgravity\s+wells?\b",
        "scifi_term",
        "Космос/НФ: «гравитационный колодец / гравитационная яма». Не «скважина гравитации»."
    ),
    idiom!(
        "hab module",
        r"(?i)\bhab\s+(?:modules?|units?|rings?|domes?|bays?|decks?|sections?)\b",
        "scifi_term",
        "Космос/НФ (от habitat): «жилой модуль / жилой отсек / купол». Не «модуль хаба»!"
    ),
    idiom!(
        "hard dock / docking clamp",
        r"(?i)\b(?:hard[-\s]dock(?:s|ed|ing)?|docking\s+(?:clamp|port|collar|ring|bay)s?)\b",
        "scifi_term",
        "«Жёсткая стыковка, стыковочный узел, захват». Не «твёрдый док»."
    ),
    idiom!(
        "hard vacuum",
        r"(?i)\bhard\s+vacuum\b",
        "scifi_term",
        "Космос/НФ: «глубокий вакуум / открытый космос / безвоздушное пространство». Не «твёрдый/жёсткий вакуум»!"
    ),
    idiom!(
        "heat shield",
        r"(?i)\bheat[-\s]+shields?\b",
        "scifi_term",
        "Космонавтика: «теплозащитный экран / тепловой щит / теплозащита». Не «щит жары»."
    ),
    idiom!(
        "heat sink / radiator",
        r"(?i)\bheat\s+(?:sink|dump|radiator)s?\b",
        "scifi_term",
        "«Теплоотвод, радиатор-излучатель». Не «тепловая раковина» и не «батарея отопления»."
    ),
    idiom!(
        "Hohmann transfer",
        r"(?i)\bhohmann\s+transfer(?:\s+orbit)?\b",
        "scifi_term",
        "«Гомановская траектория, гомановский перелёт». Не «перенос Хоманна»."
    ),
    idiom!(
        "hull breach",
        r"(?i)\bhull\s+breach(?:es|ed)?\b",
        "scifi_term",
        "Космос/флот: «пробоина в корпусе / разгерметизация отсека». Не «нарушение корпуса»!"
    ),
    idiom!(
        "inertial dampener",
        r"(?i)\binertial\s+dampen(?:er|ers)\b",
        "scifi_term",
        "«компенсатор инерции / гаситель перегрузок»; не «инерционный глушитель»."
    ),
    idiom!(
        "inertial dampers",
        r"(?i)\binertial(?:[-‐‑–]|\s+)damp(?:en)?ers?\b",
        "scifi_term",
        "Фантастические «компенсаторы инерции», «гасители перегрузок». Не «инерционные заслонки»."
    ),
    idiom!(
        "ion drive",
        r"(?i)\bion\s+(?:drive|thruster|engine)\b",
        "scifi_term",
        "«ионный двигатель»; не «двигатель ионов»."
    ),
    idiom!(
        "jump drive",
        r"(?i)\bjump\s+drive\b",
        "scifi_term",
        "«двигатель мгновенного прыжка / гипердвигатель»; не «прыжковый привод»."
    ),
    idiom!(
        "Kessler syndrome",
        r"(?i)\bkessler\s+syndrome\b",
        "scifi_term",
        "«Синдром Кесслера»: каскад столкновений обломков на орбите. Не «болезнь Кесслера»."
    ),
    idiom!(
        "Lagrange point",
        r"(?i)\b(?:Lagrang(?:e|ian)\s+points?)\b",
        "scifi_term",
        "Точка Лагранжа (либрации)."
    ),
    idiom!(
        "life support",
        r"(?i)\blife[-\s]+support(?:\s+(?:systems?|units?|modules?|failure|offline))?\b",
        "scifi_term",
        "Космос/мед.: «система жизнеобеспечения / СЖО / аппарат ИВЛ». Не «поддержка жизни»."
    ),
    idiom!(
        "light-lag",
        r"(?i)\blight[-\s](?:lag|delay)s?\b",
        "scifi_term",
        "«Задержка сигнала из-за скорости света». Не «световое отставание»."
    ),
    idiom!(
        "light-year",
        r"(?i)\blight(?:[-‐‑–]|\s+)?years?\b",
        "scifi_term",
        "«Световой год» — мера расстояния, не времени. В сравнении light-years ahead можно «далеко впереди»."
    ),
    idiom!(
        "mag boots",
        r"(?i)\b(?:mag|magnetic)[-\s]?boots?\b",
        "scifi_term",
        "Магнитные ботинки, «магнитки». Здесь boot — не багажник."
    ),
    idiom!(
        "nanite",
        r"(?i)\bnanites?\b",
        "scifi_term",
        "«нанороботы/наночастицы»; не «наниты» без нужды."
    ),
    idiom!(
        "neural interface",
        r"(?i)\bneural\s+interfaces?\b",
        "scifi_term",
        "«нейроинтерфейс»; не «нервный интерфейс»."
    ),
    idiom!(
        "O'Neill cylinder",
        r"(?i)\bO['’]Neill\s+cylinders?\b",
        "scifi_term",
        "«цилиндр О’Нила (космическая станция)»; не «цилиндр О'Нилла»."
    ),
    idiom!(
        "orbital decay",
        r"(?i)\borbital\s+decay\b",
        "scifi_term",
        "Космонавтика: «снижение / деградация орбиты» (сход с орбиты). Не «орбитальное гниение/распад»!"
    ),
    idiom!(
        "orbital insertion",
        r"(?i)\b(?:(?:(?:lunar|mars|martian|earth)\s+)?(?:orbital|orbit)\s+insertion|insertion\s+into\s+(?:a\s+|an\s+|the\s+)?(?:low\s+|high\s+|lunar\s+|martian\s+|parking\s+)?orbit)\b",
        "scifi_term",
        "«Выход на орбиту», для аппарата «выведение на орбиту». Не «орбитальная вставка». Уточните, вокруг какого тела."
    ),
    idiom!(
        "orbital/braking burn",
        r"(?i)\b(?:retrograde|prograde|braking|orbital|insertion|correction|flip[-\s]+and|high[-\s]+g|hard|transfer)\s+burns?\b",
        "scifi_term",
        "Космонавтика: «тормозной/корректирующий импульс / включение маршевых двигателей». Не «ожог»!"
    ),
    idiom!(
        "parachute canopy",
        r"(?i)\b(?:parachute|chute)\s+canopy\b",
        "scifi_term",
        "Купол парашюта. Не «фонарь» и не «полог»."
    ),
    idiom!(
        "planetfall",
        r"(?i)\bplanetfall\b",
        "scifi_term",
        "«высадка/прибытие на планету»; не «падение планеты»."
    ),
    idiom!(
        "plasma rifle",
        r"(?i)\bplasma\s+(?:rifle|weapon|cannon|torch)\b",
        "scifi_term",
        "«плазменная винтовка/пушка»; не «плазменная плавильная»."
    ),
    idiom!(
        "point defense",
        r"(?i)\bpoint(?:[-‐‑]|\s+)defen[cs]e(?:\s+(?:systems?|guns?|batter(?:y|ies)|turrets?|lasers?))?\b",
        "scifi_term",
        "На корабле «оборона ближнего рубежа», о защите отдельной цели «объектовая оборона». Не «точечная защита» по умолчанию."
    ),
    idiom!(
        "quantum entanglement",
        r"(?i)\bquantum\s+entanglement\b",
        "scifi_term",
        "«квантовая запутанность»; не «квантовое переплетение» (калька)."
    ),
    idiom!(
        "radiation shield/sickness",
        r"(?i)\bradiation\s+(?:shields?|shielding|sickness|poisoning|belts?|doses?|burns?|storms?|shelters?)\b",
        "scifi_term",
        "Физика/НФ: «радиационная защита / лучевая болезнь / радиационные пояса». Не «болезнь излучения»."
    ),
    idiom!(
        "railgun",
        r"(?i)\brail[- ]?guns?\b",
        "scifi_term",
        "«рельсотрон / электромагнитная пушка»; не «железнодорожная пушка»."
    ),
    idiom!(
        "reaction mass",
        r"(?i)\breaction\s+mass\b",
        "scifi_term",
        "В ракетной технике «рабочее тело» — вещество, которое двигатель выбрасывает для создания тяги. Не обязательно топливо."
    ),
    idiom!(
        "reactive metal/gas/armor",
        r"(?i)\breactive\s+(?:metals?|gas(?:es)?|chemicals?|elements?|armor|armour)\b",
        "scifi_term",
        "Химия/военн.: «химически активный металл/газ»; reactive armor — «динамическая защита». Не «реактивный»!"
    ),
    idiom!(
        "redshift / blueshift",
        r"(?i)\b(?:red|blue)[- ]?shift(?:s|ed|ing)?\b",
        "scifi_term",
        "«красное/синее смещение»; не «красный сдвиг»."
    ),
    idiom!(
        "reentry blackout",
        r"(?i)\b(?:re[-\s]?entry|communications?|comms)\s+blackout\b",
        "scifi_term",
        "«Пропадание связи при входе в атмосферу» из-за плазмы. Не «затмение связи»."
    ),
    idiom!(
        "safety/umbilical tether",
        r"(?i)\b(?:safety|umbilical|magnetic|space|skyhook|suit|orbital|carbon)\s+tethers?\b",
        "scifi_term",
        "Космос/НФ: «страховочный фал / трос / пуповина / привязь». Не «поводок»!"
    ),
    idiom!(
        "sensor array",
        r"(?i)\bsensor\s+arrays?\b",
        "scifi_term",
        "«массив/комплекс датчиков»; не «сенсорный массив» (канц.)."
    ),
    idiom!(
        "slingshot maneuver",
        r"(?i)\b(?:slingshot\s+(?:maneuver|manoeuvre|trajectory|orbit|effect)|gravity\s+assist)\b",
        "scifi_term",
        "Космонавтика: «гравитационный манёвр / гравитационная праща». Не «манёвр рогатки»!"
    ),
    idiom!(
        "solar sail",
        r"(?i)\b(?:solar|photon|light)(?:[-‐‑]|\s+)sails?\b",
        "scifi_term",
        "«Солнечный парус», «световой парус». Тягу даёт давление света, не солнечный ветер. Не путайте с батареей."
    ),
    idiom!(
        "space elevator",
        r"(?i)\bspace\s+elevators?\b",
        "scifi_term",
        "«космический лифт»; устоялось."
    ),
    idiom!(
        "spin gravity",
        r"(?i)\b(?:spin|rotational|centrifugal|artificial|thrust)\s+gravity\b",
        "scifi_term",
        "Космос/НФ: «центробежная / искусственная гравитация / тяжесть от ускорения». Не «вращательная тяжесть»."
    ),
    idiom!(
        "stasis pod",
        r"(?i)\b(?:stasis|hibernation|sleep)\s+(?:pod|chamber|field|tube|bay)s?\b",
        "scifi_term",
        "«Капсула анабиоза, стазис-камера». Не «под стазиса» и не «стручок»."
    ),
    idiom!(
        "station-keeping",
        r"(?i)\bstation[-\s]keeping\b",
        "scifi_term",
        "«Удержание позиции, точки стояния». Не «сохранение станции»."
    ),
    idiom!(
        "subspace radio",
        r"(?i)\bsubspace\s+(?:radio|channel|transmission|comm(?:s|unication)?)\b",
        "scifi_term",
        "«подпространственная связь/радио»; не «радио подпространства»."
    ),
    idiom!(
        "suit telemetry",
        r"(?i)\bsuit\s+(?:telemetry|comms|display|hud|seal|seals|integrity|pressure)\b",
        "scifi_term",
        "Космос/НФ: «телеметрия / герметичность скафандра». Не «телеметрия костюма»!"
    ),
    idiom!(
        "technological singularity",
        r"(?i)\btechnological\s+singularity\b",
        "scifi_term",
        "«технологическая сингулярность»; не «техническая особенность»."
    ),
    idiom!(
        "terraforming",
        r"(?i)\bterraform(?:ing|s|ed)?\b",
        "scifi_term",
        "«терраформирование/преобразование планеты»; не «формирование земли»."
    ),
    idiom!(
        "the bends",
        r"(?i)\b(?:the\s+bends|decompression\s+sickness)\b",
        "scifi_term",
        "«Кессонная болезнь» при резком сбросе давления. Не «изгибы»."
    ),
    idiom!(
        "tidal lock",
        r"(?i)\b(?:tidally\s+locked|tidal\s+lock(?:ing|ed)?)\b",
        "scifi_term",
        "Астрономия/НФ: «приливный захват / синхронное вращение» (всегда одной стороной к звезде). Не «приливной замок»."
    ),
    idiom!(
        "tightbeam",
        r"(?i)\btight[-\s]?beam(?:s|ed|ing)?\b",
        "scifi_term",
        "«Направленная передача узким лучом». Не «тугой луч»."
    ),
    idiom!(
        "time dilation",
        r"(?i)\btime(?:[-‐‑]|\s+)dilation\b",
        "scifi_term",
        "В теории относительности «замедление времени» относительно другого наблюдателя. Не «расширение времени»."
    ),
    idiom!(
        "tractor beam",
        r"(?i)\btractor\s+beams?\b",
        "scifi_term",
        "«лучевой захват / притягивающий луч»; не «тракторный луч»."
    ),
    idiom!(
        "transponder ping",
        r"(?i)\btransponder\s+(?:ping|code|signal|squawk)s?\b",
        "scifi_term",
        "Отклик, код транспондера, «ответчика». Не «пинг» без нужды."
    ),
    idiom!(
        "umbilical",
        r"(?i)\bumbilical\s+(?:cord|line|connection|tower|bridge)s?\b",
        "scifi_term",
        "Техника: «кабель-мачта, шланг питания и наддува». Не «пуповина» вне родов."
    ),
    idiom!(
        "vac suit / pressure suit",
        r"(?i)\b(?:vac(?:uum)?[-\s]suit|pressure\s+suit)s?\b",
        "scifi_term",
        "«Скафандр (вакуумный, высотный)». Не «вакуумный костюм»."
    ),
    idiom!(
        "warp drive",
        r"(?i)\bwarp\s+(?:drive|speed|field|core)\b",
        "scifi_term",
        "«варп-двигатель / сверхсветовой режим»; не «искривлённый привод»."
    ),
    idiom!(
        "wet navy",
        r"(?i)\bwet[-\s]nav(?:y|ies)\b",
        "scifi_term",
        "«Морской флот» в противовес космическому. Не «мокрый флот»."
    ),
    idiom!(
        "wormhole",
        r"(?i)\bwormholes?\b",
        "scifi_term",
        "«червоточина / кротовая нора»; не «червячная дыра»."
    ),
    idiom!(
        "zero-g / microgravity",
        r"(?i)\b(?:zero[-\s]*g|null[-\s]*g|micro[-\s]*gravity)\b",
        "scifi_term",
        "Космос/НФ: «невесомость / микрогравитация». Избегайте жаргонного «ноль-джи» вне прямой речи."
    ),
];

static COMPILED_IDIOMS: LazyLock<Vec<CompiledIdiom>> = LazyLock::new(|| {
    IDIOM_SPECS
        .iter()
        .map(|spec| CompiledIdiom {
            spec,
            regex: Regex::new(spec.pattern).expect("valid idiom regex"),
        })
        .collect()
});

struct LocalIndex {
    matcher: aho_corasick::AhoCorasick,
    ids: Vec<Vec<usize>>,
    fallback: Vec<usize>,
}

static LOCAL_INDEX: LazyLock<LocalIndex> = LazyLock::new(|| {
    let mut prefixes = std::collections::BTreeMap::<Vec<u8>, Vec<usize>>::new();
    let mut fallback = Vec::new();
    for (id, spec) in IDIOM_SPECS.iter().enumerate() {
        let hir = regex_syntax::parse(spec.pattern).expect("validated idiom");
        let seq = regex_syntax::hir::literal::Extractor::new()
            .limit_literal_len(5)
            .limit_total(2048)
            .extract(&hir);
        let Some(values) = seq
            .literals()
            .filter(|v| !v.is_empty() && v.iter().all(|p| !p.as_bytes().is_empty()))
        else {
            fallback.push(id);
            continue;
        };
        for literal in values {
            prefixes
                .entry(literal.as_bytes().to_vec())
                .or_default()
                .push(id);
        }
    }
    LocalIndex {
        matcher: aho_corasick::AhoCorasick::new(prefixes.keys()).expect("validated prefixes"),
        ids: prefixes.into_values().collect(),
        fallback,
    }
});

pub(crate) fn idiom_labels() -> impl Iterator<Item = (&'static str, &'static str)> {
    IDIOM_SPECS
        .iter()
        .filter(|s| s.category == "idiom")
        .map(|s| (s.label, s.hint_ru))
}

pub fn local_matches(
    text: &str,
) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> + '_ {
    let index = &*LOCAL_INDEX;
    let mut candidates = index.fallback.clone();
    for hit in index.matcher.find_overlapping_iter(text.as_bytes()) {
        if !text.is_char_boundary(hit.start())
            || text[..hit.start()].ends_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            continue;
        }
        candidates.extend_from_slice(&index.ids[hit.pattern().as_usize()]);
    }
    candidates.sort_unstable();
    candidates.dedup();
    candidates.into_iter().filter_map(move |index| {
        let item = &COMPILED_IDIOMS[index];
        bounded_matches(item, text).next()?;
        Some((item.spec.label, item.spec.category, item.spec.hint_ru))
    })
}

fn bounded_matches<'a>(
    item: &'a CompiledIdiom,
    text: &'a str,
) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    // Some alternatives in older patterns only assert one boundary.
    let in_word = |c: char| c.is_alphanumeric() || c == '_';
    item.regex
        .find_iter(text)
        .filter(move |m| {
            !text[..m.start()].ends_with(in_word) && !text[m.end()..].starts_with(in_word)
        })
        .map(|m| m.range())
}

pub(crate) fn occurrences<'a>(
    text: &'a str,
    label: &str,
) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    COMPILED_IDIOMS
        .iter()
        .find(|item| item.spec.label == label)
        .into_iter()
        .flat_map(move |item| bounded_matches(item, text))
}

static HTML_ITALIC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<(?:i|em)\b[^>]*>([^<]{1,120})</(?:i|em)>").expect("regex"));
static MD_STAR_ITALIC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\*([^*\n]{2,90})\*").expect("regex"));
static MD_UNDER_ITALIC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[\s(])_([^_\n]{2,90})_").expect("regex"));
static CURLY_QUOTE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[‘“]([^’”\n]{2,64})[’”]").expect("regex"));
static ASCII_DQUOTE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""([^"\n]{2,64})""#).expect("regex"));
static HYPHEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([A-Za-z][A-Za-z0-9]*(?:-[A-Za-z][A-Za-z0-9]*){1,2})\b").expect("regex")
});
static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[a-z]{6,}\b").expect("regex"));

const COMMON_STOP_SPANS: &[&str] = &[
    "the",
    "and",
    "but",
    "not",
    "yes",
    "no",
    "oh",
    "ah",
    "well",
    "okay",
    "ok",
    "hey",
    "hi",
    "what",
    "why",
    "how",
    "who",
    "where",
    "when",
    "that",
    "this",
    "there",
    "here",
    "she",
    "he",
    "it",
    "they",
    "you",
    "we",
    "me",
    "him",
    "her",
    "them",
    "us",
    "my",
    "your",
    "his",
    "our",
    "their",
    "all",
    "one",
    "two",
    "very",
    "just",
    "too",
    "so",
    "now",
    "then",
    "very",
    "really",
    "actually",
    "maybe",
    "perhaps",
    "never",
    "always",
    "right",
    "wrong",
    "sorry",
    "please",
    "thanks",
    "sure",
    "wait",
    "stop",
    "hello",
    "goodbye",
    "don't",
    "didn't",
    "can't",
    "won't",
    "i'm",
    "you're",
    "we're",
    "it's",
    "was",
    "were",
    "is",
    "are",
    "be",
    "been",
    "had",
    "has",
    "have",
    "did",
    "do",
    "does",
    "will",
    "would",
    "could",
    "should",
    "must",
    "can",
    "may",
    "anything",
    "nothing",
    "something",
    "everything",
    "someone",
    "anyone",
    "nobody",
];

const COMMON_HYPHENATED: &[&str] = &[
    "well-known",
    "long-term",
    "short-term",
    "real-time",
    "one-way",
    "two-way",
    "half-hour",
    "up-to-date",
    "high-tech",
    "old-fashioned",
    "full-time",
    "part-time",
    "day-to-day",
    "face-to-face",
    "first-class",
    "second-hand",
    "large-scale",
    "small-scale",
    "wide-eyed",
    "open-mouthed",
    "high-speed",
    "low-level",
    "high-level",
    "mid-air",
    "off-line",
    "on-line",
    "self-aware",
    "self-control",
    "non-stop",
    "so-called",
    "all-out",
    "well-being",
    "co-worker",
    "ex-wife",
    "ex-husband",
    "good-looking",
    "matter-of-fact",
    "last-minute",
    "heavy-duty",
    "hard-wired",
    "far-reaching",
    "fast-moving",
    "slow-moving",
    "built-in",
    "follow-up",
    "back-up",
    "make-up",
    "set-up",
    "check-in",
    "run-down",
    "break-down",
    "all-purpose",
    "brand-new",
    "close-up",
    "double-check",
    "empty-handed",
    "ever-changing",
    "eye-opening",
    "first-time",
    "free-for-all",
    "full-scale",
    "hand-held",
    "hard-won",
    "ill-fated",
    "in-depth",
    "left-hand",
    "right-hand",
    "life-size",
    "like-minded",
    "long-range",
    "short-range",
    "low-key",
    "middle-aged",
    "mind-blowing",
    "next-door",
    "off-duty",
    "on-screen",
    "open-ended",
    "out-of-date",
    "over-the-top",
    "passer-by",
    "point-blank",
    "ready-made",
    "red-hot",
    "self-made",
    "semi-final",
    "short-lived",
    "single-minded",
    "state-of-the-art",
    "step-by-step",
    "straight-faced",
    "time-consuming",
    "top-secret",
    "two-thirds",
    "one-third",
    "three-quarters",
    "well-lit",
    "well-made",
    "well-worn",
    "world-class",
    "year-old",
    "years-old",
    "second-guessing",
    "side-effect",
    "non-human",
    "re-entry",
    "pre-war",
    "post-war",
    "cross-section",
    "counter-attack",
    "all-consuming",
    "decision-making",
    "problem-solving",
    "ever-present",
    "wide-ranging",
    "fast-paced",
    "deep-seated",
    "narrow-minded",
    "open-minded",
    "warm-hearted",
    "cold-blooded",
    "half-hearted",
    "light-hearted",
    "absent-minded",
    "good-natured",
    "well-meaning",
    "ill-tempered",
    "short-tempered",
    "level-headed",
    "clear-headed",
    "heavy-handed",
    "single-handed",
    "bare-handed",
    "left-handed",
    "right-handed",
    "two-handed",
    "one-handed",
    "far-flung",
    "half-empty",
    "half-full",
    "half-dead",
    "half-asleep",
    "half-open",
    "half-closed",
    "half-hearted",
    "half-smile",
    "half-step",
    "half-way",
    "mid-sentence",
    "mid-stride",
    "mid-flight",
    "mid-word",
    "mid-morning",
    "mid-afternoon",
    "non-existent",
    "self-contained",
    "self-evident",
    "self-conscious",
    "self-destructive",
    "self-interest",
    "self-sufficient",
    "self-respect",
    "self-defense",
    "self-defence",
    "well-dressed",
    "well-equipped",
    "well-fed",
    "well-founded",
    "well-kept",
    "well-mannered",
    "well-paid",
    "well-placed",
    "well-read",
    "well-received",
    "well-trained",
    "well-travelled",
    "well-understood",
    "well-used",
    "well-versed",
];

const NUMBER_PREFIXES: &[&str] = &[
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

fn normalize_span(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’' && c != '-')
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn is_number_hyphen(lower: &str) -> bool {
    let mut parts = lower.split('-');
    let (Some(a), Some(b)) = (parts.next(), parts.next()) else {
        return false;
    };
    parts.next().is_none()
        && NUMBER_PREFIXES.contains(&a)
        && matches!(
            b,
            "one" | "two" | "three" | "four" | "five" | "six" | "seven" | "eight" | "nine"
        )
}

fn context_snippet(text: &str, start: usize, end: usize) -> String {
    let mut lo = start.saturating_sub(42);
    while lo > 0 && !text.is_char_boundary(lo) {
        lo -= 1;
    }
    let mut hi = (end + 42).min(text.len());
    while hi < text.len() && !text.is_char_boundary(hi) {
        hi += 1;
    }
    text[lo..hi].replace(['\r', '\n'], " ").trim().to_string()
}

fn push_bucket(
    buckets: &mut HashMap<String, (usize, Vec<String>)>,
    key: String,
    text: &str,
    start: usize,
    end: usize,
    max_examples: usize,
) {
    let entry = buckets.entry(key).or_insert_with(|| (0, Vec::new()));
    entry.0 += 1;
    if entry.1.len() < max_examples {
        entry.1.push(context_snippet(text, start, end));
    }
}

fn is_meaningful_span(norm: &str, max_words: usize, reject_sentence_punct: bool) -> bool {
    if norm.len() < 3 || COMMON_STOP_SPANS.contains(&norm) {
        return false;
    }
    if norm.chars().all(|c| !c.is_ascii_alphabetic()) {
        return false;
    }
    if reject_sentence_punct
        && (norm.ends_with('.') || norm.ends_with('!') || norm.ends_with('?') || norm.contains(','))
    {
        return false;
    }
    let wc = norm.split_whitespace().count();
    wc >= 1 && wc <= max_words
}

fn is_en_dictionary_word(morph: &MorphEngine, lower: &str) -> bool {
    morph
        .en_dict()
        .analyze(lower)
        .into_iter()
        .any(|a| a.source == EnSource::Dictionary)
}

pub(crate) fn has_ascii_word_neologism(morph: &MorphEngine, word: &str) -> bool {
    if is_en_dictionary_word(morph, word) {
        return false;
    }
    // Rescue simple regular inflections the dictionary may omit.
    for suffix in ["s", "es", "ed", "ing", "er", "ly"] {
        if let Some(stem) = word.strip_suffix(suffix)
            && stem.len() >= 4
            && is_en_dictionary_word(morph, stem)
        {
            return false;
        }
    }
    true
}

/// Scan English source text (plain text or raw XHTML) for:
/// 1. Known idioms, literary allusions, and false-friend collocations
/// 2. Recurring italic/emphasized spans (`<i>`, `<em>`, `*...*`, `_..._`)
/// 3. Recurring short quoted slang/euphemisms (`‘...’`, `“...”`, `"..."`)
/// 4. Recurring hyphenated compounds & non-dictionary neologisms (`enmorph`)
pub fn scan_idiom_allusion_radar(
    en_text: &str,
    morph: &MorphEngine,
    config: &RadarConfig,
) -> IdiomAllusionReport {
    let mut hits: Vec<RadarHit> = Vec::new();
    let max_ex = config.max_examples;

    // 1. Idioms & literary allusions (curated universal EN bank)
    let mut idiom_count = 0usize;
    for item in COMPILED_IDIOMS.iter() {
        let mut count = 0usize;
        let mut samples = Vec::new();
        for m in item.regex.find_iter(en_text) {
            count += 1;
            if samples.len() < max_ex {
                samples.push(context_snippet(en_text, m.start(), m.end()));
            }
        }
        if count > 0 {
            idiom_count += 1;
            hits.push(RadarHit {
                term: item.spec.label.to_string(),
                kind: RadarKind::IdiomAllusion,
                count,
                hint_ru: Some(item.spec.hint_ru.to_string()),
                category: item.spec.category.to_string(),
                sample_contexts: samples,
            });
        }
    }

    // 2. Recurring italic spans (HTML <i>/<em> and Markdown *...* / _..._)
    let mut italic_buckets: HashMap<String, (usize, Vec<String>)> = HashMap::new();
    for re in [&*HTML_ITALIC_RE, &*MD_STAR_ITALIC_RE, &*MD_UNDER_ITALIC_RE] {
        for cap in re.captures_iter(en_text) {
            let Some(m) = cap.get(1) else { continue };
            let raw = m.as_str();
            // Skip scene breaks like `* * *`.
            if raw.trim().is_empty() || raw.contains('*') {
                continue;
            }
            let norm = normalize_span(raw);
            if is_meaningful_span(&norm, config.max_italic_words, false) {
                push_bucket(
                    &mut italic_buckets,
                    norm,
                    en_text,
                    m.start(),
                    m.end(),
                    max_ex,
                );
            }
        }
    }
    let mut italic_hits: Vec<RadarHit> = italic_buckets
        .into_iter()
        .filter(|(_, (count, _))| *count >= config.min_italic_count)
        .map(|(term, (count, sample_contexts))| RadarHit {
            term,
            kind: RadarKind::RecurringItalic,
            count,
            hint_ru: None,
            category: "italic".to_string(),
            sample_contexts,
        })
        .collect();
    italic_hits.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.term.cmp(&b.term)));
    let italic_count = italic_hits.len();
    hits.extend(italic_hits);

    // 3. Recurring short quoted slang / euphemisms (skip full dialogue lines)
    let mut quoted_buckets: HashMap<String, (usize, Vec<String>)> = HashMap::new();
    for re in [&*CURLY_QUOTE_RE, &*ASCII_DQUOTE_RE] {
        for cap in re.captures_iter(en_text) {
            let Some(m) = cap.get(1) else { continue };
            let raw = m.as_str().trim();
            if raw.ends_with('.') || raw.ends_with('!') || raw.ends_with('?') {
                continue;
            }
            let norm = normalize_span(raw);
            if is_meaningful_span(&norm, config.max_quoted_words, true) {
                push_bucket(
                    &mut quoted_buckets,
                    norm,
                    en_text,
                    m.start(),
                    m.end(),
                    max_ex,
                );
            }
        }
    }
    let mut quoted_hits: Vec<RadarHit> = quoted_buckets
        .into_iter()
        .filter(|(_, (count, _))| *count >= config.min_quoted_count)
        .map(|(term, (count, sample_contexts))| RadarHit {
            term,
            kind: RadarKind::RecurringQuoted,
            count,
            hint_ru: None,
            category: "quoted_term".to_string(),
            sample_contexts,
        })
        .collect();
    quoted_hits.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.term.cmp(&b.term)));
    let quoted_count = quoted_hits.len();
    hits.extend(quoted_hits);

    // 4. Hyphenated compounds & non-dictionary neologisms (enmorph)
    let common_hyph: HashSet<&str> = COMMON_HYPHENATED.iter().copied().collect();
    let mut neo_buckets: HashMap<String, (usize, &'static str, Vec<String>)> = HashMap::new();
    for m in HYPHEN_RE.find_iter(en_text) {
        let lower = m.as_str().to_lowercase();
        if lower.len() < 5
            || common_hyph.contains(lower.as_str())
            || is_number_hyphen(&lower)
            || lower.starts_with("re-")
        {
            continue;
        }
        // Skip hyphenations where any part is digits-only (like `10-foot`).
        if lower
            .split('-')
            .any(|p| p.chars().all(|c| c.is_ascii_digit()))
        {
            continue;
        }
        let entry = neo_buckets
            .entry(lower)
            .or_insert_with(|| (0, "hyphenated", Vec::new()));
        entry.0 += 1;
        if entry.2.len() < max_ex {
            entry.2.push(context_snippet(en_text, m.start(), m.end()));
        }
    }
    // Single-word lowercase non-dictionary neologisms (skip capitalized proper names).
    let mut word_cache: HashMap<String, bool> = HashMap::new();
    for m in WORD_RE.find_iter(en_text) {
        let w = m.as_str();
        if w.len() < config.min_neologism_chars {
            continue;
        }
        // Avoid double-counting pieces inside hyphenated compounds already scanned.
        let prev_hyph = en_text[..m.start()].ends_with('-');
        let next_hyph = en_text[m.end()..].starts_with('-');
        if prev_hyph || next_hyph {
            continue;
        }
        let is_neo = *word_cache
            .entry(w.to_string())
            .or_insert_with(|| has_ascii_word_neologism(morph, w));
        if !is_neo {
            continue;
        }
        let entry = neo_buckets
            .entry(w.to_string())
            .or_insert_with(|| (0, "non_dict", Vec::new()));
        entry.0 += 1;
        if entry.2.len() < max_ex {
            entry.2.push(context_snippet(en_text, m.start(), m.end()));
        }
    }

    let mut neo_hits: Vec<RadarHit> = neo_buckets
        .into_iter()
        .filter(|(_, (count, _, _))| *count >= config.min_neologism_count)
        .map(|(term, (count, cat, sample_contexts))| RadarHit {
            term,
            kind: RadarKind::Neologism,
            count,
            hint_ru: None,
            category: cat.to_string(),
            sample_contexts,
        })
        .collect();
    neo_hits.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.term.cmp(&b.term)));
    let neologism_count = neo_hits.len();
    hits.extend(neo_hits);

    // Final sort: curated idioms/allusions first (by count desc), then italics,
    // quoted slang, and neologisms (preserving balanced budget when capped).
    hits.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.term.cmp(&b.term))
    });
    if hits.len() > config.max_items {
        hits.truncate(config.max_items);
    }

    IdiomAllusionReport {
        hits,
        idiom_count,
        italic_count,
        quoted_count,
        neologism_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn morph() -> MorphEngine {
        MorphEngine::bundled().expect("bundled enmorph")
    }

    #[test]
    fn detects_idioms_allusions_italics_quotes_and_neologisms() {
        let m = morph();
        let sample = r#"
            <p>This telltale heart was a configurable feast of a vessel. It wasn't rocket science,
            but entropy was the house that always won, so we cut all manner of corners with extreme prejudice.</p>
            <p>We kept <i>We ran</i> in mind. Later <i>We ran</i> came back, alongside ‘buffing’ and ‘buffing’.</p>
            <p>Our milkwater tube and wage-worth bonus arrived. The milkwater tasted awful; wage-worth stayed low.
            A <em>bio-radiosphere</em> hummed near the bio-radiosphere.</p>
        "#;
        let report = scan_idiom_allusion_radar(sample, &m, &RadarConfig::default());
        let has = |kind: RadarKind, needle: &str| {
            report
                .hits
                .iter()
                .any(|h| h.kind == kind && h.term.contains(needle))
        };
        assert!(
            has(RadarKind::IdiomAllusion, "telltale heart"),
            "{:?}",
            report.hits
        );
        assert!(has(RadarKind::IdiomAllusion, "moveable/configurable feast"));
        assert!(has(RadarKind::IdiomAllusion, "rocket science"));
        assert!(has(RadarKind::IdiomAllusion, "the house always wins"));
        assert!(has(RadarKind::IdiomAllusion, "cut corners"));
        assert!(has(RadarKind::IdiomAllusion, "with extreme prejudice"));
        assert!(has(RadarKind::RecurringItalic, "we ran"));
        assert!(has(RadarKind::RecurringQuoted, "buffing"));
        assert!(has(RadarKind::Neologism, "milkwater"));
        assert!(has(RadarKind::Neologism, "wage-worth"));
        assert!(has(RadarKind::Neologism, "bio-radiosphere"));

        let digest = report.format_for_bible(4000);
        assert!(digest.contains("telltale heart"));
        assert!(digest.contains("buffing"));
        assert!(digest.contains("milkwater"));
    }

    #[test]
    fn skips_scene_breaks_and_number_hyphens() {
        let m = morph();
        let text = "* * *\n\nHe waited twenty-one years and thirty-five days.\n\n* * *\n\n\"Yes,\" she said. \"Yes,\" he said.";
        let report = scan_idiom_allusion_radar(text, &m, &RadarConfig::default());
        assert!(
            !report
                .hits
                .iter()
                .any(|h| h.term == "twenty-one" || h.term == "thirty-five"),
            "{:?}",
            report.hits
        );
        assert!(
            !report.hits.iter().any(|h| h.term == "yes"),
            "{:?}",
            report.hits
        );
    }

    #[test]
    fn prefilter_agrees_with_full_radar_and_separates_intelligence_senses() {
        for term in [
            "artificial intelligence",
            "human intelligence",
            "military intelligence",
            "intelligence agency",
        ] {
            assert_eq!(
                local_matches(term)
                    .map(|(label, _, _)| label)
                    .collect::<Vec<_>>(),
                [term]
            );
        }
        let corpus = IDIOM_SPECS
            .iter()
            .map(|s| s.label)
            .collect::<Vec<_>>()
            .join(". ");
        let expected = COMPILED_IDIOMS
            .iter()
            .filter(|entry| entry.regex.is_match(&corpus))
            .map(|entry| entry.spec.label)
            .collect::<Vec<_>>();
        assert_eq!(
            local_matches(&corpus).map(|x| x.0).collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn local_index_retains_variants_and_anchors() {
        let represented: HashSet<_> = LOCAL_INDEX
            .ids
            .iter()
            .flatten()
            .chain(&LOCAL_INDEX.fallback)
            .collect();
        assert_eq!(represented.len(), IDIOM_SPECS.len());
        assert!(IDIOM_SPECS.len() >= 1128);
        for text in [
            "They kick the bucket.",
            "He kicked the bucket.",
            "“Kicking the bucket?”",
        ] {
            assert!(local_matches(text).any(|(k, _, _)| k == "kick the bucket"));
        }
        assert!(!local_matches("She broke the iceberg.").any(|(k, _, _)| k == "break the ice"));
        assert!(!local_matches("He kicked the buckets.").any(|(k, _, _)| k == "kick the bucket"));
    }

    #[test]
    fn no_idiom_regex_matches_bare_common_verbs() {
        let bare = "go goes going gone went take took break broke bite bit draw drew stick stuck";
        for item in COMPILED_IDIOMS.iter() {
            assert!(
                !item.regex.is_match(bare),
                "idiom regex `{}` ({}) matched bare common verbs!",
                item.spec.label,
                item.spec.pattern
            );
        }
    }

    #[test]
    fn regression_shroud_full_en_radar() {
        let path = Path::new(r"D:\translator\output\shroud_v2\audit_pack\Shroud_EN_full.txt");
        if !path.exists() {
            return;
        }
        let en = std::fs::read_to_string(path).expect("read Shroud_EN_full.txt");
        let m = morph();
        let cfg = RadarConfig {
            max_items: 250,
            ..RadarConfig::default()
        };
        let report = scan_idiom_allusion_radar(&en, &m, &cfg);
        let terms: HashSet<&str> = report.hits.iter().map(|h| h.term.as_str()).collect();
        for expected in [
            "telltale heart",
            "moveable/configurable feast",
            "rocket science",
            "elbow room",
            "cut corners",
            "the house always wins",
            "with extreme prejudice",
            "cap in hand",
            "skeleton crew",
            "battle royale",
            "ignis fatuus",
            "aerial data/survey",
            "missile weapon",
            "luxury/habitat tank",
            "sample tank",
            "living-ness",
            "wage-worth",
            "milkwater",
        ] {
            assert!(
                terms.contains(expected),
                "expected radar hit `{expected}` missing on Shroud; got {} idioms, {} neo",
                report.idiom_count,
                report.neologism_count
            );
        }
        println!(
            "SHROUD RADAR OK: idioms={} italics={} quoted={} neologisms={}",
            report.idiom_count, report.italic_count, report.quoted_count, report.neologism_count
        );
    }
}
