//! Detached input-shape contract for the v4.1.7 Core read tool at
//! 11bcbf23d30b2332483e78bbcd29b3be6cebdbb6: tools-core.ts:304-330,
//! kernel.ts:824-825 and fsops.ts:17.
//!
//! The caller supplies already decoded, bounded fields from an admitted Core
//! request. This is not a JSON parser, transport, authorization or root
//! selector. In particular this module does not choose wire errors or
//! JSON duplicate-key semantics, expand globs or touch the filesystem.

#[derive(Clone, Copy)]
pub enum Value<'a> {
    /// Decoded array items; None marks a non-string item. Strings not
    /// representable as Rust str are outside this adapter's input domain.
    Array(&'a [Option<&'a str>]),
    /// A decoded numeric value, not a coerced string or boolean.
    Number(f64),
    Other,
}

pub type Field<'a> = (&'a str, Value<'a>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    InvalidShape,
    /// Repeated known field in the supplied decoded pairs. This makes no
    /// claim about how v4 decodes duplicate JSON keys.
    AmbiguousField,
}

/// Validated shape only. Paths are borrowed unchanged and are not granted.
pub struct ReadArguments<'a> {
    paths: Vec<&'a str>,
    start_line: Option<u32>,
    end_line: Option<u32>,
    max_bytes: Option<u32>,
}

impl<'a> ReadArguments<'a> {
    pub fn paths(&self) -> &[&'a str] {
        &self.paths
    }

    pub fn start_line(&self) -> Option<u32> {
        self.start_line
    }

    pub fn end_line(&self) -> Option<u32> {
        self.end_line
    }

    pub fn max_bytes(&self) -> Option<u32> {
        self.max_bytes
    }
}

pub fn normalize<'a>(fields: &[Field<'a>]) -> Result<ReadArguments<'a>, Reject> {
    const PATHS_MAX: usize = 20;
    const PATH_UTF16_MAX: usize = 4096;
    const LINE_MAX: u32 = 100_000_000;
    const BYTES_MAX: u32 = 512 * 1024;

    if fields.len() > 4 {
        return Err(Reject::InvalidShape);
    }
    let (mut paths, mut start_line, mut end_line, mut max_bytes) = (None, None, None, None);
    for &(name, value) in fields {
        let slot = match name {
            "paths" => &mut paths,
            "start_line" => &mut start_line,
            "end_line" => &mut end_line,
            "max_bytes" => &mut max_bytes,
            _ => return Err(Reject::InvalidShape),
        };
        if slot.replace(value).is_some() {
            return Err(Reject::AmbiguousField);
        }
    }

    let Some(Value::Array(items)) = paths else {
        return Err(Reject::InvalidShape);
    };
    if !(1..=PATHS_MAX).contains(&items.len()) {
        return Err(Reject::InvalidShape);
    }
    let mut paths = Vec::with_capacity(items.len());
    for &item in items {
        let path = item.ok_or(Reject::InvalidShape)?;
        // JavaScript counts UTF-16 code units rather than UTF-8 bytes or
        // Unicode scalars; only inspect enough units to reject long input.
        if path.is_empty() || path.encode_utf16().take(PATH_UTF16_MAX + 1).count() > PATH_UTF16_MAX
        {
            return Err(Reject::InvalidShape);
        }
        paths.push(path);
    }

    Ok(ReadArguments {
        paths,
        start_line: optional_number(start_line, LINE_MAX)?,
        end_line: optional_number(end_line, LINE_MAX)?,
        max_bytes: optional_number(max_bytes, BYTES_MAX)?,
    })
}

fn optional_number(value: Option<Value<'_>>, upper: u32) -> Result<Option<u32>, Reject> {
    match value {
        None => Ok(None),
        // Finite, integral, and strictly within the bounded u32 range
        // before conversion. No defaults or cross-field range policy.
        Some(Value::Number(number))
            if (1.0..=f64::from(upper)).contains(&number) && number.fract() == 0.0 =>
        {
            Ok(Some(number as u32))
        }
        Some(_) => Err(Reject::InvalidShape),
    }
}

#[cfg(test)]
mod tests {
    use super::{Reject, Value, normalize};

    #[test]
    fn preserves_requested_path_order_duplicates_and_omitted_arguments() {
        let paths = [
            Some("  /fixture/a*  "),
            Some("Q:\\fixture\\β"),
            Some("  /fixture/a*  "),
        ];
        let input = [("paths", Value::Array(&paths))];
        let result = normalize(&input).unwrap();
        assert_eq!(
            result.paths(),
            &["  /fixture/a*  ", "Q:\\fixture\\β", "  /fixture/a*  "]
        );
        assert_eq!(
            (result.start_line(), result.end_line(), result.max_bytes()),
            (None, None, None)
        );
    }

    #[test]
    fn matches_path_counts_and_counts_utf16_code_units() {
        let exact = "🟦".repeat(2048);
        let over = format!("{exact}a");
        let fitting = [Some(exact.as_str()); 20];
        let too_many = [Some("a"); 21];
        let bad_item = [Some(over.as_str())];
        let empty = [Some("")];
        assert_eq!(
            normalize(&[("paths", Value::Array(&fitting))])
                .unwrap()
                .paths()
                .len(),
            20
        );
        for paths in [&[][..], &too_many, &bad_item, &empty, &[Some("a"), None]] {
            assert_eq!(
                normalize(&[("paths", Value::Array(paths))]).err(),
                Some(Reject::InvalidShape)
            );
        }
    }

    #[test]
    fn accepts_integral_numbers_in_range_and_does_not_reorder_the_range() {
        let paths = [Some("/fixture/inert.txt")];
        let input = [
            ("max_bytes", Value::Number(524_288.0)),
            ("end_line", Value::Number(1.0)),
            ("paths", Value::Array(&paths)),
            ("start_line", Value::Number(1e8)),
        ];
        let result = normalize(&input).unwrap();
        assert_eq!(result.start_line(), Some(100_000_000));
        assert_eq!(result.end_line(), Some(1));
        assert_eq!(result.max_bytes(), Some(524_288));
    }

    #[test]
    fn refuses_wrong_shape_unknown_fields_and_out_of_range_numbers() {
        let paths = [Some("/fixture/owned.txt")];
        assert_eq!(normalize(&[]).err(), Some(Reject::InvalidShape));
        assert_eq!(
            normalize(&[("paths", Value::Other)]).err(),
            Some(Reject::InvalidShape)
        );
        for (key, value) in [
            ("unknown", Value::Number(1.0)),
            ("start_line", Value::Other),
            ("start_line", Value::Number(0.0)),
            ("end_line", Value::Number(100_000_001.0)),
            ("max_bytes", Value::Number(524_289.0)),
            ("max_bytes", Value::Number(1.5)),
            ("max_bytes", Value::Number(f64::INFINITY)),
            ("max_bytes", Value::Number(f64::NAN)),
        ] {
            let result = normalize(&[("paths", Value::Array(&paths)), (key, value)]);
            assert_eq!(result.err(), Some(Reject::InvalidShape));
        }
    }

    #[test]
    fn duplicate_decoded_fields_are_not_guessed() {
        let first = [Some("one")];
        let second = [Some("two")];
        assert_eq!(
            normalize(&[
                ("paths", Value::Array(&first)),
                ("paths", Value::Array(&second))
            ])
            .err(),
            Some(Reject::AmbiguousField)
        );
        assert_eq!(
            normalize(&[
                ("paths", Value::Array(&first)),
                ("max_bytes", Value::Number(1.0)),
                ("max_bytes", Value::Number(1.0)),
            ])
            .err(),
            Some(Reject::AmbiguousField)
        );
    }
}
