use super::*;
use agentengine_core::Reload;

static EN: Tuning<Messages> = Tuning::new(
    "en.toml",
    r#"
hello = "Hello, {name}!"
coins = { one = "{count} coin", other = "{count} coins" }
"#,
);
static DE: Tuning<Messages> = Tuning::new("de.toml", "hello = 'Hallo, {name}!'");
static AR: Tuning<Messages> = Tuning::new(
    "ar.toml",
    r#"
coins = { zero = "zero", one = "one", two = "two", few = "few", many = "many", other = "other" }
hello = "مرحبًا، {name}!"
"#,
);
static JA: Tuning<Messages> = Tuning::new("ja.toml", r#"coins = { one = "one", other = "{count} 枚" }"#);
static TEXTS: Languages = Languages::new(&[("en", &EN), ("de", &DE), ("ar", &AR), ("ja", &JA)]);

#[test]
fn names_fallback_and_arguments() {
    assert_eq!(TEXTS.table("DE-AT"), "de");
    assert_eq!(TEXTS.language("de_AT"), "de");
    assert_eq!(TEXTS.number("qps-long", 12345), "12,345");
    assert_eq!(TEXTS.language("fr"), "en");
    assert_eq!(TEXTS.format("de", "hello", &[("name", "{name}")]), "Hallo, {name}!");
    assert_eq!(TEXTS.format("ar", "hello", &[("name", "Lee")]), "مرحبًا، \u{2068}Lee\u{2069}!");
    assert_eq!(TEXTS.subtitle("de", "Ada", "Ada: $hello"), "Ada: Hallo, {name}!");
    assert_eq!(TEXTS.line("de", "$missing"), "[missing]");
    assert_eq!(TEXTS.line("de", "literal"), "literal");
    assert_eq!(TEXTS.plural("de", "coins", 1000), "1,000 coins");
    assert_eq!(TEXTS.number("de", "1234.50".parse::<Decimal>().unwrap()), "1.234,50");
    assert_eq!(TEXTS.number("ar-u-nu-arab", 123), "١٢٣");
    assert!(TEXTS.plural("qps-long", "coins", 3).len() > "3 coins".len() * 2);
}

#[test]
fn plural_categories_include_visible_fraction_digits() {
    for (n, form) in [(0, "zero"), (1, "one"), (2, "two"), (3, "few"), (11, "many"), (100, "other")] {
        assert_eq!(TEXTS.plural("ar", "coins", n), form);
    }
    assert_eq!(TEXTS.plural("ja", "coins", 1), "1 枚");
    assert_eq!(TEXTS.plural("en", "coins", 1), "1 coin");
    assert_eq!(TEXTS.plural("en", "coins", "1.0".parse::<Decimal>().unwrap()), "1.0 coins");
}

#[test]
fn a_bad_edit_keeps_the_previous_translation() {
    static FILE: Tuning<Messages> = Tuning::new("en.toml", "title = 'One'");
    static BOOK: Languages = Languages::new(&[("en", &FILE)]);
    assert_eq!(BOOK.text("en", "title"), "One");
    FILE.replace("title = 'Two'").unwrap();
    assert!(FILE.replace("title = { one = 'One' }").is_err());
    assert_eq!(BOOK.text("en", "title"), "Two");
}

#[test]
fn a_region_can_choose_the_script_table() {
    static ZH: Languages = Languages::new(&[("en", &EN), ("zh-Hant", &JA), ("zh-Hans", &DE)]);
    static REGIONS: Languages = Languages::new(&[
        ("en", &EN),
        ("zh-CN", &DE),
        ("zh-TW", &JA),
        ("zh-HK", &AR),
        ("de-DE", &DE),
        ("pt-BR", &EN),
        ("sr-Cyrl", &EN),
    ]);
    for (tag, table) in [
        ("zh-Hans-CN", "zh-CN"),
        ("zh-Hans", "zh-CN"),
        ("zh-Hant-TW", "zh-TW"),
        ("zh-Hant-HK", "zh-HK"),
        ("de-AT", "de-DE"),
        ("pt", "pt-BR"),
        ("sr-Latn", "en"),
    ] {
        assert_eq!(REGIONS.table(tag), table, "{tag}");
    }
    assert_eq!(ZH.table("zh"), "zh-Hans");
    for tag in ["zh_TW", "zh-HK", "zh-MO", "zh-Hant-TW"] {
        assert_eq!(ZH.table(tag), "zh-Hant");
    }
    for tag in ["zh-CN", "zh_SG", "zh-Hans-CN"] {
        assert_eq!(ZH.table(tag), "zh-Hans");
    }
}

#[test]
fn currency_is_literal_and_a_dollar_can_be_escaped() {
    assert_eq!(TEXTS.subtitle("de", "", "The price: $20"), "The price: $20");
    assert_eq!(TEXTS.line("de", "$5 is all I have."), "$5 is all I have.");
    assert_eq!(TEXTS.line("en", "$$hello"), "$hello");
}

#[test]
fn a_voice_actor_can_have_a_translated_name() {
    static ACTOR: Tuning<Messages> = Tuning::new("actor.toml", "'speaker.friend' = 'Anna'\nhello = 'Hallo!'");
    static LINES: Languages = Languages::new(&[("de", &ACTOR)]);
    assert_eq!(LINES.subtitle("de", "friend", "friend: $hello"), "Anna: Hallo!");
}

#[test]
fn plural_slots_use_the_requested_digits() {
    static COUNT: Tuning<Messages> = Tuning::new("arabic.toml", "n = '{count}'");
    static NUMBERS: Languages = Languages::new(&[("ar", &COUNT)]);
    assert_eq!(NUMBERS.plural("ar-u-nu-arab", "n", 123), "١٢٣");
}

#[test]
fn a_long_label_does_not_require_an_extra_font() {
    assert!(TEXTS.text("qps-long", "hello").is_ascii());
}

#[test]
fn format_counts_with_the_players_full_locale() {
    static MONEY: Tuning<Messages> = Tuning::new("n.toml", "n = '{count}'");
    static NUMBERS: Languages = Languages::new(&[("de", &MONEY), ("ar", &MONEY)]);
    let language = NUMBERS.language("ar-u-nu-arab");
    assert_eq!(NUMBERS.plural(language, "n", 123), "١٢٣");
    assert_eq!(NUMBERS.plural("de-CH", "n", 98765), NUMBERS.number("de-CH", 98765));
}

#[test]
fn a_dialogue_copy_keeps_its_display_name_unless_the_catalog_has_one() {
    static FILE: Tuning<Messages> = Tuning::new("actors.toml", "'speaker.you' = 'Du'");
    static LABELS: Languages = Languages::new(&[("de", &FILE)]);
    assert_eq!(LABELS.speaker("de", "ada", "Ada"), "Ada");
    assert_eq!(LABELS.speaker("de", "you", "You"), "Du");
}
