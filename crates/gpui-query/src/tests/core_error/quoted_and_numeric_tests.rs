use crate::core::QueryError;

#[test]
fn sanitized_redacts_json_double_quoted_token_value() {
    let clean = QueryError::response(r#"{"token":"s3cr3tvalue"}"#).sanitized();
    assert_eq!(clean.message(), r#"{"token":"[REDACTED_TOKEN]"}"#);
}

#[test]
fn sanitized_redacts_json_access_token_value() {
    let clean = QueryError::response(r#"{"access_token":"eyJ.secret"}"#).sanitized();
    assert_eq!(clean.message(), r#"{"access_token":"[REDACTED_TOKEN]"}"#);
}

#[test]
fn sanitized_redacts_single_quoted_token_value() {
    let clean = QueryError::response("'token': 's3cr3tvalue'").sanitized();
    assert_eq!(clean.message(), "'token': '[REDACTED_TOKEN]'");
}

#[test]
fn sanitized_redacts_spaced_json_access_token_value() {
    let clean = QueryError::response(r#"{ "access_token": "eyJ.secret" }"#).sanitized();
    assert_eq!(clean.message(), r#"{ "access_token": "[REDACTED_TOKEN]" }"#);
}

#[test]
fn sanitized_redacts_backtick_quoted_token_value() {
    let clean = QueryError::response("`token`: `s3cr3tvalue`").sanitized();
    assert_eq!(clean.message(), "`token`: `[REDACTED_TOKEN]`");
}

#[test]
fn sanitized_redacts_quoted_token_value_containing_spaces_whole() {
    let clean = QueryError::response(r#"token="two words secret""#).sanitized();
    assert_eq!(clean.message(), r#"token="[REDACTED_TOKEN]""#);
}

#[test]
fn sanitized_quoted_token_redaction_keeps_text_after_closing_quote() {
    let clean = QueryError::response(r#"token="two words secret" public"#).sanitized();
    assert_eq!(clean.message(), r#"token="[REDACTED_TOKEN]" public"#);
}

#[test]
fn sanitized_redacts_unterminated_quoted_token_to_end_of_input() {
    let clean = QueryError::response(r#"token="two words secret"#).sanitized();
    assert_eq!(clean.message(), r#"token="[REDACTED_TOKEN]"#);
    assert!(!clean.message().contains("two"));
    assert!(!clean.message().contains("words"));
    assert!(!clean.message().contains("secret"));
}

#[test]
fn sanitized_quoted_empty_token_value_has_no_redaction_marker() {
    let clean = QueryError::response(r#""token":"""#).sanitized();
    assert_eq!(clean.message(), r#""token":"""#);
    assert!(!clean.message().contains("[REDACTED_TOKEN]"));
}

#[test]
fn sanitized_quoted_single_char_token_value_redacts_without_panic() {
    let clean = QueryError::response(r#""token": "x""#).sanitized();
    assert_eq!(clean.message(), r#""token": "[REDACTED_TOKEN]""#);
    assert!(!clean.message().contains("\"x\""));
}

#[test]
fn sanitized_quoted_token_word_in_prose_leaves_following_text_intact() {
    let clean = QueryError::response(r#"the "token" count"#).sanitized();
    assert_eq!(clean.message(), r#"the "token" count"#);
    assert!(clean.message().contains("count"));
    assert!(!clean.message().contains("[REDACTED_TOKEN]"));
}

#[test]
fn sanitized_redacts_numeric_label_email_domains() {
    for email in ["admin@163.com", "alice@126.com", "ops@360.cn", "dev@42.io"] {
        let clean = QueryError::response(email).sanitized();
        assert_eq!(clean.message(), "[REDACTED_EMAIL]", "{email}");
        for fragment in email.split('@') {
            assert!(!clean.message().contains(fragment), "{email}");
        }
    }
}

#[test]
fn sanitized_leaves_numeric_label_with_non_alpha_tld_untouched() {
    let clean = QueryError::response("build@2.0.0-rc1").sanitized();
    assert!(clean.message().contains("build@2.0.0-rc1"));
    assert!(!clean.message().contains("[REDACTED_EMAIL]"));
}
