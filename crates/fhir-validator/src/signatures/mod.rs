//! Digital signatures: reading and checking them. Nothing here makes signatures.
//!
//! The Java validator leaves this to the Nimbus library, whose error texts end up in messages, so
//! errors here are the texts of Nimbus's exceptions.

pub mod canonical;
pub mod certificate;
pub mod compare;
mod der;
mod ed25519;
pub mod jose;
pub mod jwk;
pub mod scanner;

/// The text of Java's exception for a call on `null`.
pub(crate) fn null_call(method: &str, what: &str) -> String {
    format!("Cannot invoke \"{method}\" because {what} is null")
}

#[cfg(test)]
mod tests {
    use super::certificate::Certificate;
    use super::{jose, jwk, scanner};
    use std::collections::BTreeMap;

    // Made for this test with another implementation.
    const TOKEN: &str = "eyJhbGciOiJFUzI1NiIsImtpZCI6ImsifQ.aGVsbG8.UhdLlgbqJqIc-5j5tKi1pELaw1VYfTlldrEBr-EM87rmo63nTR0g3yf8182oZE7JfCpMAHhO7J8GxyZ5AvtDKg";
    const KEYS: &str = r#"{"keys":[{"kty":"new"},{"kty":"EC","crv":"P-256","kid":"k","x":"V7unMvVwpvLW5pmXkabvZAnFBCfiPYFxLIfYkW8tuog","y":"LKxJwlqN5RU7Z274iTuilpJw3bipRk4EGb7n22zVD44","x5c":["MIIBrjCCAVWgAwIBAgIEEjSrzTAKBggqhkjOPQQDAjA9MQswCQYDVQQGEwJVUzEWMBQGCSqGSIb3DQEJARYHYUBiLm9yZzEWMBQGA1UEAwwNSGFuY29jaywgSm9objAeFw0yNjExMjEwMDAwMDBaFw0yODAxMDUwMDAwMDBaMD0xCzAJBgNVBAYTAlVTMRYwFAYJKoZIhvcNAQkBFgdhQGIub3JnMRYwFAYDVQQDDA1IYW5jb2NrLCBKb2huMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEV7unMvVwpvLW5pmXkabvZAnFBCfiPYFxLIfYkW8tuogsrEnCWo3lFTtnbviJO6KWknDduKlGTgQZvufbbNUPjqNDMEEwIAYDVR0RBBkwF6AOBgMqAwSgBwwFaGVsbG+GBXVybjp4MB0GA1UdDgQWBBSDBw70FTC6UIvxcFr8wdH2C038hzAKBggqhkjOPQQDAgNHADBEAiBZDEWWU3sMav70V/VkbSmF0dYOfUVweXA0pNKd7pSNegIgLkzvSOaKZ44RK5DWAhiOhIw9dnwT2TE2vLjNR+XWk58="]}]}"#;

    #[test]
    fn checks_a_token() {
        let keys = jwk::parse_set(KEYS).unwrap();
        let [key] = &keys[..] else { panic!("the unknown kind of key is skipped") };
        let verify = |token: &str| jose::Jws::parse(token).and_then(|t| t.verify(&key.key, &[]));
        assert_eq!(verify(TOKEN), Ok(true));
        assert_eq!(verify(&TOKEN.replace(".aGVsbG8.", ".aGVsbG9.")), Ok(false));
        let error = verify(TOKEN.rsplit_once('.').unwrap().0).unwrap_err();
        assert!(error.ends_with("Missing second delimiter"), "{error}");
        let other = KEYS.replace("\"y\":\"", "\"y\":\"A");
        assert!(jwk::parse_set(&other).unwrap_err().ends_with("are not on the P-256 curve"));
    }

    #[test]
    fn gives_the_names_of_a_certificate() {
        let files = BTreeMap::from([("folder/keys.JSON".to_string(), KEYS.as_bytes().to_vec())]);
        let found = scanner::find(&files, "k").unwrap().unwrap();
        assert!(scanner::find(&files, "other").unwrap().is_none());
        let certificate = found.certificate.unwrap();
        assert_eq!(certificate.subject.rfc2253(), "CN=Hancock\\, John,1.2.840.113549.1.9.1=#16076140622e6f7267,C=US");
        let mut names = certificate.names();
        names.sort();
        assert_eq!(names, [
            "1.2.3.4",
            "CN=\"Hancock, John\", OID.1.2.840.113549.1.9.1=a@b.org, C=US",
            "CN=Hancock\\, John,1.2.840.113549.1.9.1=#16076140622e6f7267,C=US",
            "cn=hancock\\, john,1.2.840.113549.1.9.1=#16076140622e6f7267,c=us",
            "hello",
            "urn:x",
        ].map(String::from));
        assert_eq!((certificate.serial_hex(), certificate.serial_decimal()), ("1234abcd".into(), "305441741".into()));
        let cut = Certificate::read(&certificate.source[..99]).err().unwrap();
        assert!(cut.ends_with("Incomplete BER/DER data"), "{cut}");
    }
}
