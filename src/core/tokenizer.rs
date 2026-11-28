const SUFFIXES: &[&str] = &["ing", "ern", "ed", "en", "er", "es", "e", "n", "s"];
const MIN_STEM: usize = 3;
const MIN_TOKEN: usize = 2;

pub struct Tokenizer;

impl Tokenizer {
    /// Lowercases the text, splits it at every character that is not alphanumeric, drops tokens
    /// shorter than 2 characters and stems the rest.
    pub fn terms(text: &str) -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|token| token.chars().count() >= MIN_TOKEN)
            .map(Self::stem)
            .collect()
    }

    /// Turns a trailing `ies` into `y` and returns. Otherwise removes the first matching suffix of
    /// `SUFFIXES` as long as one matches and at least 3 characters remain. Expects a lowercase
    /// word.
    pub fn stem(word: &str) -> String {
        let mut chars: Vec<char> = word.chars().collect();
        if chars.len() > MIN_STEM && chars.ends_with(&['i', 'e', 's']) {
            chars.truncate(chars.len() - 3);
            chars.push('y');
            return chars.into_iter().collect();
        }
        'strip: loop {
            for suffix in SUFFIXES {
                let suffix: Vec<char> = suffix.chars().collect();
                if chars.ends_with(&suffix) && chars.len() - suffix.len() >= MIN_STEM {
                    chars.truncate(chars.len() - suffix.len());
                    continue 'strip;
                }
            }
            break;
        }
        chars.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lowercases_and_drops_short_tokens() {
        assert_eq!(
            Tokenizer::terms("Extract -d exdir, a ZIP-Archive!"),
            ["extract", "exdir", "zip", "archiv"]
        );
    }

    #[test]
    fn inflections_meet_in_one_stem() {
        for (words, stem) in [
            (&["file", "files"][..], "fil"),
            (&["delete", "deleted", "deleting"][..], "delet"),
            (&["directory", "directories"][..], "directory"),
            (&["datei", "dateien"][..], "datei"),
            (&["ordner", "ordnern"][..], "ord"),
            (&["folder", "folders"][..], "fold"),
            (&["process", "processes"][..], "proc"),
            (&["extrahieren", "extrahiere"][..], "extrahi"),
            (&["older"][..], "old"),
            (&["löschen", "lösche"][..], "lösch"),
        ] {
            for word in words {
                assert_eq!(Tokenizer::stem(word), stem, "{word}");
            }
        }
    }

    #[test]
    fn keeps_short_stems() {
        assert_eq!(Tokenizer::stem("des"), "des");
        assert_eq!(Tokenizer::stem("ies"), "ies");
        assert_eq!(Tokenizer::stem("tar"), "tar");
        assert_eq!(Tokenizer::stem("rm"), "rm");
    }
}
