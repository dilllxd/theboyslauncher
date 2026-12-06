//! Shared, best-effort privacy filter. Apply before upload and again at ingestion.
//! Not a guarantee of anonymity. Review logs before sharing them.
use regex::Regex;
use std::sync::LazyLock;
static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?i)Bearer\s+[A-Za-z0-9._~+/=-]+", "Bearer [hidden]"),
        (r#"(?i)(--(?:accessToken|session|clientToken|refreshToken|username|uuid)(?:"|')?(?:\s*[,=:]\s*|\s+))(?:"[^"]*"|'[^']*'|[^\s,\]]+)"#, "${1}[hidden]"),
        (r#"(?i)((?:"|')?(?:access[_-]?token|refresh[_-]?token|client[_-]?token|session(?:[_-]?id)?|authorization|password)(?:"|')?\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,;\]}]+)"#, "${1}[hidden]"),
        (r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\b", "[token hidden]"),
        (r"(?i)(?:[a-z]:[\\/]+users[\\/]+[^\\/\r\n]+|/(?:Users|home)/[^/\s]+|/root)","~"),
        (r"(?i)\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b","[email hidden]"),
        (r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?::[0-9]{1,5})?\b","[IP hidden]"),
        // IPv6 requires at least two colons, also matches compressed forms and zones.

    ].into_iter().map(|(p,r)|(Regex::new(p).unwrap(),r)).collect()
});
pub fn redact(input: &str) -> String {
    static V6: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[0-9a-f:]*:[0-9a-f:]+(?:%[a-z0-9]+)?").unwrap());
    let s = RULES.iter().fold(input.to_owned(), |s, (re, replacement)| {
        re.replace_all(&s, *replacement).into_owned()
    });
    V6.replace_all(&s, |c: &regex::Captures| {
        let candidate = c[0].split('%').next().unwrap();
        if candidate.parse::<std::net::Ipv6Addr>().is_ok() {
            "[IP hidden]".to_owned()
        } else {
            c[0].to_owned()
        }
    })
    .into_owned()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secrets() {
        let s = redact(
            r#"--accessToken abc "access_token":"secret" sessionId=xyz Authorization: Bearer abc.def.xyz --username Dylan"#,
        );
        for secret in ["abc", "secret", "xyz", "Dylan"] {
            assert!(!s.contains(secret), "{s}");
        }
    }
    #[test]
    fn launcher_argument_lists() {
        for text in [
            r#"args [--accessToken, private123, --username, PrivatePlayer]"#,
            r#""--accessToken", "private123""#,
            "--accessToken=private123",
        ] {
            let clean = redact(text);
            assert!(
                !clean.contains("private123") && !clean.contains("PrivatePlayer"),
                "{clean}"
            );
        }
    }
    #[test]
    fn homes() {
        for home in [
            r"C:\Users\Dylan\mods",
            "/Users/Lily/mods",
            "/home/dylan/mods",
            "/root/mods",
        ] {
            let s = redact(home);
            assert!(s.starts_with('~'), "{s}");
            assert!(!s.contains("Dylan") && !s.contains("Lily") && !s.contains("dylan"));
        }
    }
    #[test]
    fn network() {
        let s = redact("a@b.dev 192.168.1.2:25565 [2001:db8::1] ::1");
        for secret in ["a@b.dev", "192.168", "2001", "::1"] {
            assert!(!s.contains(secret), "{s}");
        }
    }
    #[test]
    fn useful_text_survives() {
        let s = "[16:42:11] Minecraft 1.20.1 Forge 47.2.0 java.lang.Exception at Mod.java:23";
        assert_eq!(redact(s), s);
    }
}
