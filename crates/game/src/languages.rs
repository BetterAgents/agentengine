//! One hot-reloaded TOML table per language. Lookup belongs in presentation. Neither a
//! computer's locale nor a translated sentence should decide the next tick.
use crate::{Settings, Tuning};
use agentengine_reflect::Reflect;
use icu_decimal::DecimalFormatter;
pub use icu_decimal::input::Decimal;
use icu_locale_core::Locale;
use icu_plurals::{PluralCategory, PluralRules};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// A string, or a table of cardinal plural forms. Missing categories use `other`.
#[derive(Default, Reflect)]
#[reflect(text = "other")]
pub struct Message {
    pub zero: Option<String>,
    pub one: Option<String>,
    pub two: Option<String>,
    pub few: Option<String>,
    pub many: Option<String>,
    pub other: String,
}

/// Keys and messages of one language.
pub type Messages = BTreeMap<String, Message>;

type Table = (&'static str, &'static Tuning<Messages>);

/// The first language is the fallback. Call [Self::register] in `Game::settings`.
pub struct Languages {
    tables: &'static [Table],
    system: OnceLock<String>,
}

impl Languages {
    pub const fn new(tables: &'static [Table]) -> Self {
        Self { tables, system: OnceLock::new() }
    }

    pub fn register(&'static self, settings: &mut Settings) {
        settings.languages = Some(self);
        for (_, table) in self.tables {
            settings.tables.push(*table);
        }
    }

    fn find(&self, tag: &str) -> Option<Table> {
        let exact = |name: &str| self.tables.iter().copied().find(|(code, _)| code.eq_ignore_ascii_case(name));
        if let Some(table) = exact(tag) {
            return Some(table);
        }
        let base = tag.split('-').next()?;
        if base.eq_ignore_ascii_case("zh") {
            // Match both spellings, e.g. zh-TW and zh-Hant-TW. Prefer the
            // regional variant, then the same writing system as the fonts.
            let (names, writing) = crate::letters::spoken(tag).ok()?;
            let mut same = None;
            for &table in self.tables {
                let Ok((_, other)) = crate::letters::spoken(table.0) else { continue };
                if other == writing {
                    if names.iter().any(|n| n.eq_ignore_ascii_case(table.0)) {
                        return Some(table);
                    }
                    same.get_or_insert(table);
                }
            }
            return same.or_else(|| {
                let equivalent = if writing == "zh-HK" {
                    "zh-Hant"
                } else if writing == "zh-Hant" {
                    "zh-HK"
                } else {
                    return None;
                };
                self.tables
                    .iter()
                    .copied()
                    .find(|(code, _)| crate::letters::spoken(code).is_ok_and(|(_, other)| other == equivalent))
            });
        }
        let mut name = tag;
        while let Some((parent, _)) = name.rsplit_once('-') {
            if let Some(table) = exact(parent) {
                return Some(table);
            }
            name = parent;
        }
        // If only regional tables exist, prefer the first for the same language and script.
        let wanted = tag.parse::<Locale>().ok()?.id;
        self.tables.iter().copied().find(|(code, _)| {
            code.parse::<Locale>()
                .is_ok_and(|other| other.id.language == wanted.language && other.id.script == wanted.script)
        })
    }

    fn fallback(&self) -> &'static str {
        self.tables.first().map_or("", |t| t.0)
    }

    /// Resolve the player's choice, or the system's preferred languages for an empty
    /// choice. Use an explicit language in picture tests. `qps-long` expands fallback text.
    pub fn language<'a>(&'a self, choice: &'a str) -> &'a str {
        if choice == "qps-long" {
            return "qps-long";
        }
        if choice.is_empty() {
            return self.system.get_or_init(|| {
                sys_locale::get_locales()
                    .map(|tag| tag.replace('_', "-"))
                    .find(|tag| self.find(tag).is_some())
                    .unwrap_or_else(|| self.fallback().into())
            });
        }
        if choice.contains('_') {
            return self.find(&choice.replace('_', "-")).map_or(self.fallback(), |t| t.0);
        }
        // Keep region and number-system preferences even when the matching
        // catalog has a shorter name. They matter to fonts, plurals and digits.
        if self.find(choice).is_some() { choice } else { self.fallback() }
    }

    /// Name of the chosen table without extra regional preferences.
    pub fn table(&self, choice: &str) -> &'static str {
        self.find(self.language(choice)).map_or(self.fallback(), |t| t.0)
    }

    /// A message without arguments. A missing key shows itself in brackets.
    pub fn text(&self, language: &str, key: &str) -> String {
        self.render(language, key, None, &[])
    }

    /// Translate a `$key` in a dialogue or cutscene. `$$` displays a literal dollar.
    pub fn line(&self, language: &str, line: &str) -> String {
        let Some(key) = line.strip_prefix('$') else { return line.to_owned() };
        if key.starts_with('$') {
            return key.to_owned();
        }
        if key.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && key.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return self.text(language, key);
        }
        line.to_owned()
    }

    pub(crate) fn subtitle(&self, language: &str, actor: &str, line: &str) -> String {
        let Some(speech) =
            line.strip_prefix(actor).and_then(|rest| rest.strip_prefix(": ")).filter(|_| !actor.is_empty())
        else {
            return self.line(language, line);
        };
        let who = self.speaker(language, actor, actor);
        format!("{who}: {}", self.line(language, speech))
    }

    /// Translate an actor's display name while keeping the dialogue or voice identifier.
    pub fn speaker(&self, language: &str, actor: &str, default: &str) -> String {
        let key = format!("speaker.{actor}");
        if self.lookup(self.language(language), &key).is_some() {
            self.text(language, &key)
        } else {
            default.to_owned()
        }
    }

    fn lookup(&self, code: &str, key: &str) -> Option<(&'static str, &'static Message)> {
        let lookup = |(tag, file): Table| Some((tag, file.try_get().ok()?.get(key)?));
        self.find(code).and_then(lookup).or_else(|| self.tables.first().copied().and_then(lookup))
    }

    /// Substitute named arguments such as `{name}`. Values cannot introduce new slots.
    pub fn format(&self, language: &str, key: &str, args: &[(&str, &str)]) -> String {
        self.render(language, key, None, args)
    }

    /// Choose a cardinal form and fill `{count}`. Pass a [Decimal] to preserve visible
    /// fractional places, for example `"1.0".parse::<Decimal>()?`.
    pub fn plural(&self, language: &str, key: &str, count: impl Into<Decimal>) -> String {
        self.render(language, key, Some(count.into()), &[])
    }

    /// A localized number. Include a numbering system in the tag to choose the digits,
    /// for example `ar-u-nu-arab`.
    pub fn number(&self, language: &str, number: impl Into<Decimal>) -> String {
        let tag = match language {
            "" => self.language(""),
            "qps-long" => self.fallback(),
            _ => language,
        };
        number_in(tag, &number.into())
    }

    /// A plural with additional arguments, for example a player's name.
    pub fn render(&self, language: &str, key: &str, count: Option<Decimal>, args: &[(&str, &str)]) -> String {
        let code = self.language(language);
        let Some((tag, message)) = self.lookup(code, key) else {
            return format!("[{key}]");
        };
        let locale = if self.find(code).is_some_and(|table| table.0 == tag) { code } else { tag };
        let category = count.as_ref().and_then(|n| {
            let rules = PluralRules::try_new_cardinal(locale.parse::<Locale>().ok()?.into()).ok()?;
            Some(rules.category_for(n))
        });
        let selected = match category {
            Some(PluralCategory::Zero) => &message.zero,
            Some(PluralCategory::One) => &message.one,
            Some(PluralCategory::Two) => &message.two,
            Some(PluralCategory::Few) => &message.few,
            Some(PluralCategory::Many) => &message.many,
            _ => &None,
        };
        let mut rest = selected.as_deref().unwrap_or(&message.other);
        let rtl = agentengine_canvas::has_rtl(rest);
        let mut result = String::with_capacity(rest.len());
        let number = count.as_ref().map(|n| number_in(locale, n));
        while let Some((before, tail)) = rest.split_once('{') {
            let Some((name, after)) = tail.split_once('}') else { break };
            result.push_str(before);
            let value = number
                .as_deref()
                .filter(|_| name == "count")
                .or_else(|| args.iter().find(|a| a.0 == name).map(|a| a.1));
            match value {
                Some(value) => {
                    let isolate = !result.is_empty() || !after.is_empty();
                    let isolate = isolate && (rtl || agentengine_canvas::has_rtl(value));
                    if isolate {
                        result.push('\u{2068}');
                    }
                    result.push_str(value);
                    if isolate {
                        result.push('\u{2069}');
                    }
                }
                None => result.push_str(&rest[before.len()..rest.len() - after.len()]),
            }
            rest = after;
        }
        result.push_str(rest);
        if code == "qps-long" { format!("[! {result}  {result} !]") } else { result }
    }
}

fn number_in(tag: &str, n: &Decimal) -> String {
    tag.parse::<Locale>()
        .ok()
        .and_then(|locale| DecimalFormatter::try_new(locale.into(), Default::default()).ok())
        .map_or_else(|| n.to_string(), |f| f.format(n).to_string())
}

#[cfg(test)]
mod tests;
