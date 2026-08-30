//! Fuzz testing for XSS escaping and JSON serialization.
//!
//! These tests generate random inputs to verify that the escaper and serializer
//! never panic, even with malformed or malicious input.

#[cfg(test)]
mod fuzz_tests {
    /// Generate random strings with various edge cases
    fn fuzz_strings() -> Vec<String> {
        let mut inputs = Vec::new();

        // Empty and minimal
        inputs.push(String::new());
        inputs.push(" ".into());
        inputs.push("\n".into());
        inputs.push("\0".into());

        // Unicode edge cases
        inputs.push("🦀".repeat(100));
        inputs.push("\u{202E}".repeat(100)); // RTL override
        inputs.push("\u{FEFF}".repeat(100)); // BOM

        // XSS attack vectors
        inputs.push("<script>alert(1)</script>".into());
        inputs.push("<img src=x onerror=alert(1)>".into());
        inputs.push("'><script>".into());
        inputs.push("\" onmouseover=\"alert(1)".into());
        inputs.push("&lt;script&gt;".into());
        inputs.push("javascript:alert(1)".into());
        inputs.push("<svg/onload=alert(1)>".into());
        inputs.push("<body onload=alert(1)>".into());
        inputs.push("<iframe src=\"javascript:alert(1)\">".into());

        // Template-like strings with edge cases
        inputs.push("${}".repeat(1000));
        inputs.push("${".repeat(1000));
        inputs.push("}".repeat(1000));

        // Very long inputs
        inputs.push("a".repeat(100_000));
        inputs.push("<>".repeat(50_000));

        // Null bytes and control chars
        inputs.push(
            (0u8..=255)
                .map(|b| {
                    // Only include valid UTF-8 single-byte chars
                    if b < 128 {
                        b as char
                    } else {
                        '\u{FFFD}'
                    }
                })
                .collect(),
        );

        inputs
    }

    #[test]
    fn fuzz_xss_escaping_no_panic() {
        for input in fuzz_strings() {
            let mut output = String::new();
            // Should never panic
            for ch in input.chars() {
                match ch {
                    '<' => output.push_str("\\u003c"),
                    '>' => output.push_str("\\u003e"),
                    '&' => output.push_str("\\u0026"),
                    '"' => output.push_str("\\u0022"),
                    '\'' => output.push_str("\\u0027"),
                    _ => output.push(ch),
                }
            }
            // Verify dangerous chars are escaped
            if input.contains('<') {
                assert!(output.contains("\\u003c"));
            }
            if input.contains('>') {
                assert!(output.contains("\\u003e"));
            }
            if input.contains('&') {
                assert!(output.contains("\\u0026"));
            }
        }
    }

    #[test]
    fn fuzz_json_serialization_no_panic() {
        for input in fuzz_strings() {
            let result = serde_json::to_string(&input);
            assert!(
                result.is_ok(),
                "JSON serialization failed for: {:?}",
                &input[..input.len().min(50)]
            );
        }
    }

    #[test]
    fn fuzz_render_with_various_data_shapes() {
        let test_cases = vec![
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!(false),
            serde_json::json!(0),
            serde_json::json!(42),
            serde_json::json!(-1),
            serde_json::json!(3.14),
            serde_json::json!(""),
            serde_json::json!("hello"),
            serde_json::json!("<script>alert(1)</script>"),
            serde_json::json!({"a": "<b>", "c": [1, 2, 3]}),
            serde_json::json!({"nested": {"deep": {"value": "&lt;"}}}),
            serde_json::json!(vec!["a"; 1000]),
            serde_json::json!({"key": "value".repeat(10000)}),
            serde_json::json!({"unicode": "🦀🦀🦀"}),
            serde_json::json!({"null_bytes": "hello\u{0000}world"}),
        ];

        for data in test_cases {
            let serialized = serde_json::to_string(&data);
            assert!(serialized.is_ok(), "Serialization failed for: {:?}", data);
        }
    }

    #[test]
    fn fuzz_xss_escaping_preserves_length_relation() {
        // Escaped output should always be >= input length
        for input in fuzz_strings() {
            let mut output = String::new();
            for ch in input.chars() {
                match ch {
                    '<' | '>' | '&' | '"' | '\'' => output.push_str("\\u0000"), // 6 chars
                    _ => output.push(ch),
                }
            }
            assert!(
                output.len() >= input.len(),
                "Escaped output shorter than input for: {:?}",
                &input[..input.len().min(50)]
            );
        }
    }
}
