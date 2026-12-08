//! How well a name matches what was typed. Pure functions.

/// Keys of the US and Russian layouts, position by position.
const EN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const RU: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю";

/// What the same key presses give in the other layout.
pub fn other_layout(text: &str) -> String {
    text.chars()
        .map(|c| {
            let swap = |from: &str, to: &str| from.chars().position(|f| f == c).and_then(|i| to.chars().nth(i));
            swap(EN, RU).or_else(|| swap(RU, EN)).unwrap_or(c)
        })
        .collect()
}

/// Higher is better; None when the name does not match. Both arguments are lower case.
fn rank(name: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    // Shorter names win among equals.
    let brevity = 40 - (name.chars().count() as i32).min(40);
    if name.starts_with(query) {
        return Some(1000 + brevity);
    }
    let words = || name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    if words().any(|w| w.starts_with(query)) {
        return Some(800 + brevity);
    }
    let initials: String = words().filter_map(|w| w.chars().next()).collect();
    if initials.starts_with(query) {
        return Some(700 + brevity);
    }
    if name.contains(query) {
        return Some(500 + brevity);
    }
    // Letters in order with gaps ("tlgrm").
    if query.chars().count() < 3 {
        return None;
    }
    let mut rest = name.chars();
    let mut gaps = 0;
    for wanted in query.chars().filter(|&c| c != ' ') {
        loop {
            match rest.next() {
                Some(c) if c == wanted => break,
                Some(_) => gaps += 1,
                None => return None,
            }
        }
    }
    (gaps <= 2 * query.chars().count()).then_some(200 - gaps as i32)
}

/// Matches as typed, or as if the keyboard layout had been wrong.
pub fn score(name: &str, query: &str) -> Option<i32> {
    let name = name.to_lowercase();
    let query = query.trim().to_lowercase();
    let direct = rank(&name, &query);
    let swapped = rank(&name, &other_layout(&query)).map(|s| s - 50);
    direct.max(swapped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn better_matches_score_higher() {
        let s = |name, query| score(name, query).unwrap();
        assert!(s("Steam", "ste") > s("Steam Support Center", "ste"));
        assert!(s("Visual Studio Code", "code") > s("Unicode Tool", "code"));
        assert!(s("Visual Studio Code", "vsc") > 600);
        assert!(s("Telegram", "tlgrm") > 0);
        assert_eq!(score("Telegram", "xyz"), None);
        assert_eq!(score("Blender", "bd"), None);
        assert_eq!(score("anything", ""), Some(0));
    }

    #[test]
    fn forgives_the_wrong_layout() {
        assert_eq!(other_layout("ыеуфь"), "steam");
        assert!(score("Steam", "ыеу").is_some());
        assert!(score("Блокнот", ",kjr").is_some());
        assert!(score("work Работа", "раб").is_some());
    }
}
