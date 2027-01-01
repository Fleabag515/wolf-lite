use crate::types::{Error, Secret};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// What a new password is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kinds {
    pub lower: bool,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
}

impl Default for Kinds {
    fn default() -> Self {
        Self { lower: true, upper: true, digits: true, symbols: true }
    }
}

/// A random password with at least one character of each kind. `length` is kept between 8 and
/// 128; no kind at all means all of them. None of the characters are easily taken for another.
pub fn generate(length: usize, kinds: Kinds) -> Result<Secret, Error> {
    let all = [
        (kinds.lower, "abcdefghijkmnopqrstuvwxyz"),
        (kinds.upper, "ABCDEFGHJKLMNPQRSTUVWXYZ"),
        (kinds.digits, "23456789"),
        (kinds.symbols, "!#$%&*+-=?@_"),
    ];
    let any = all.iter().any(|(wanted, _)| *wanted);
    let sets: Vec<&[u8]> = all.iter().filter(|(wanted, _)| *wanted || !any).map(|(_, set)| set.as_bytes()).collect();
    let characters = sets.concat();
    let length = length.clamp(8, 128);
    loop {
        let mut text = Zeroizing::new(String::with_capacity(length));
        while text.len() < length {
            let mut random = [0];
            getrandom::getrandom(&mut random).map_err(|_| Error::Io("the system gives no random numbers".into()))?;
            // (the highest ones would make some characters likelier)
            if (random[0] as usize) < 256 / characters.len() * characters.len() {
                text.push(characters[random[0] as usize % characters.len()] as char);
            }
        }
        // Taking another one, not repairing this one, keeps all of them as likely as each other.
        if sets.iter().all(|set| text.bytes().any(|c| set.contains(&c))) {
            return Ok(Secret::new(text.as_str()));
        }
    }
}

#[test]
fn has_what_was_asked_for() {
    for length in [0, 8, 20, 500] {
        let password = generate(length, Kinds::default()).unwrap();
        let text = password.expose();
        assert_eq!(text.len(), length.clamp(8, 128));
        assert!(text.bytes().any(|c| c.is_ascii_lowercase()) && text.bytes().any(|c| c.is_ascii_uppercase()));
        assert!(text.bytes().any(|c| c.is_ascii_digit()) && text.bytes().any(|c| c.is_ascii_punctuation()));
        assert_ne!(password, generate(length, Kinds::default()).unwrap());
    }
    let digits = Kinds { lower: false, upper: false, digits: true, symbols: false };
    assert!(generate(12, digits).unwrap().expose().bytes().all(|c| c.is_ascii_digit()));
}
