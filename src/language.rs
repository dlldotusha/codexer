use std::{
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Russian,
    English,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::Russian,
        2 => Language::English,
        _ => system(),
    }
}

pub fn choose(russian: &'static str, english: &'static str) -> &'static str {
    match current() {
        Language::Russian => russian,
        Language::English => english,
    }
}

pub fn display_error(message: &str) -> String {
    if current() == Language::Russian {
        return message.to_owned();
    }
    let pairs = [
        (
            "Этот аккаунт уже добавлен",
            "This account has already been added",
        ),
        (
            "Нет локального снимка квоты для текущего входа",
            "No local quota snapshot for this login",
        ),
        (
            "Локальные данные входа отсутствуют",
            "Local login data is missing",
        ),
        (
            "Локальные данные входа недоступны",
            "Local login data is unavailable",
        ),
        (
            "Локальный вход ChatGPT отсутствует",
            "No local ChatGPT login",
        ),
        (
            "Метаданные входа недоступны",
            "Login metadata is unavailable",
        ),
        ("Codex не выполнил запрос", "Codex request failed"),
        ("Codex не ответил вовремя", "Codex did not respond in time"),
        (
            "Не удалось определить аккаунт нового входа",
            "Could not identify the new account",
        ),
        (
            "Не удалось проверить один из сохранённых входов на совпадение",
            "Could not check a saved account for duplicates",
        ),
        (
            "обновление входа не подтвердилось",
            "Login refresh was not confirmed",
        ),
        ("выбранный вход недоступен", "Selected account unavailable"),
        ("выбор входа изменился", "Selected account changed"),
        ("владелец входа изменился", "Account owner changed"),
        ("обновлённый вход недоступен", "Refreshed login unavailable"),
        ("некорректный ответ Codex", "Invalid response from Codex"),
        ("канал Codex закрыт", "Codex channel closed"),
        ("некорректный размер сообщения", "Invalid message size"),
        (
            "ответ фонового процесса слишком большой",
            "Background process response too large",
        ),
        (
            "Старый фоновый процесс ещё работает",
            "The old background process is still running",
        ),
        ("локальный бэкенд", "Local backend"),
        (
            "нужен конкретный локальный порт",
            "A specific local port is required",
        ),
        (
            "локальный ключ должен содержать не менее 32 символов",
            "Local key must contain at least 32 characters",
        ),
        (
            "Открой codexer в интерактивном терминале.",
            "Open codexer in an interactive terminal.",
        ),
        (
            "не удалось определить владельца входа",
            "Could not identify the account owner",
        ),
        (
            "Codex вернул квоту другого рабочего пространства",
            "Codex returned a different workspace quota",
        ),
        (
            "Codex не вернул квоту на 5 часов или 7 дней",
            "Codex did not return 5-hour or weekly quota",
        ),
        (
            "нужно перезапустить фоновый процесс codexer после обновления",
            "Restart the codexer background process after updating",
        ),
        ("локальный бэкенд недоступен", "Local backend unavailable"),
        (
            "неполный ответ фонового процесса",
            "Incomplete response from background process",
        ),
        (
            "фоновый процесс не ответил; журнал",
            "Background process did not respond; log",
        ),
        (
            "фоновый процесс уже запущен или каталог недоступен",
            "Background process already running or directory inaccessible",
        ),
        (
            "запись уже существует или достигнут предел профилей",
            "Account already exists or profile limit reached",
        ),
        (
            "сначала выполните отдельный вход в ChatGPT",
            "Sign in to ChatGPT separately first",
        ),
        ("архивный профиль не найден", "Archived account not found"),
        ("профиль не найден", "Account not found"),
        (
            "вход занят другим процессом Codex, повторите удаление позже",
            "Login is in use by another Codex process; retry deletion later",
        ),
        ("отдельный вход не найден", "Separate login not found"),
        (
            "неизвестная команда; codexer --help",
            "Unknown command; run codexer --help",
        ),
        (
            "запрос прогрева выполнен, но квота не обновлена",
            "Warm-up completed but quota refresh failed",
        ),
        (
            "прогрев выполнен, но квота не обновлена",
            "Warm-up completed but quota refresh failed",
        ),
        (
            "запрос прогрева завершился с кодом",
            "Warm-up request exited with code",
        ),
        (
            "аккаунт изменился во время прогрева",
            "Account changed during warm-up",
        ),
        ("время ожидания входа истекло", "Login timed out"),
        ("вход не подтверждён", "Login was not confirmed"),
        ("вход недоступен", "Account unavailable"),
        ("данные входа недоступны", "Login data is unavailable"),
        (
            "Вход или снимок изменился во время обновления",
            "Login or snapshot changed during refresh",
        ),
        (
            "прогрев не завершился за 90 секунд",
            "Warm-up timed out after 90 seconds",
        ),
        (
            "вход был отменён или завершился с ошибкой",
            "Login was cancelled or failed",
        ),
    ];
    let mut translated = message.to_owned();
    for (source, target) in pairs {
        translated = translated.replace(source, target);
    }
    translated
}

pub fn load(root: &Path) {
    let value = std::fs::read_to_string(root.join("language"))
        .ok()
        .and_then(|text| parse(text.trim()));
    set(value);
}

pub fn save(root: &Path, value: Option<Language>) -> std::io::Result<()> {
    use std::io::Write;
    let value = match value {
        Some(Language::Russian) => "ru",
        Some(Language::English) => "en",
        None => "auto",
    };
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(value.as_bytes())?;
    file.flush()?;
    file.persist(root.join("language"))
        .map_err(|error| error.error)?;
    set(parse(value));
    Ok(())
}

fn set(value: Option<Language>) {
    CURRENT.store(
        match value {
            None => 0,
            Some(Language::Russian) => 1,
            Some(Language::English) => 2,
        },
        Ordering::Relaxed,
    );
}

fn parse(value: &str) -> Option<Language> {
    match value {
        "ru" => Some(Language::Russian),
        "en" => Some(Language::English),
        _ => None,
    }
}

#[cfg(windows)]
fn system() -> Language {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // The primary language occupies the lower ten bits of LANGID.
    if unsafe { GetUserDefaultUILanguage() } & 0x03ff == 0x19 {
        Language::Russian
    } else {
        Language::English
    }
}

#[cfg(not(windows))]
fn system() -> Language {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    if locale.eq_ignore_ascii_case("ru")
        || locale.to_ascii_lowercase().starts_with("ru_")
        || locale.to_ascii_lowercase().starts_with("ru-")
    {
        Language::Russian
    } else {
        Language::English
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_values_are_explicit() {
        assert_eq!(parse("ru"), Some(Language::Russian));
        assert_eq!(parse("en"), Some(Language::English));
        assert_eq!(parse("auto"), None);
    }
}
