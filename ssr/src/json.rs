#![allow(dead_code)]

use std::io;

use serde_json::{
    ser::{CharEscape, CompactFormatter, Formatter},
    Serializer,
};

struct XssFormatter(CompactFormatter);

impl Default for XssFormatter {
    fn default() -> Self {
        XssFormatter(CompactFormatter)
    }
}

impl Formatter for XssFormatter {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: io::Write + ?Sized,
    {
        let mut start = 0;
        let mut code_length = 0;
        for char in fragment.chars() {
            code_length += char.len_utf8();
            let escape = match char {
                '<' | '>' | '&' => CharEscape::AsciiControl(char as u8),
                _ => continue,
            };
            if start < code_length - 1 {
                self.0
                    .write_string_fragment(writer, &fragment[start..code_length - 1])?;
            }
            self.write_char_escape(writer, escape)?;
            start = code_length;
        }
        if start < code_length {
            self.0.write_string_fragment(writer, &fragment[start..])?;
        }
        Ok(())
    }
}

pub fn to_vec<T: serde::Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut writer = Vec::new();
    to_writer(value, &mut writer)?;
    Ok(writer)
}

pub fn to_writer<T: serde::Serialize + ?Sized, W: io::Write>(
    value: &T,
    writer: &mut W,
) -> Result<(), serde_json::Error> {
    let mut ser = Serializer::with_formatter(writer, XssFormatter::default());
    value.serialize(&mut ser)?;
    Ok(())
}
