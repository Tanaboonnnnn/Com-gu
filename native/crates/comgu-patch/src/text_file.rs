//! Line-ending-preserving source view, ported from `text-file.ts` (`text_file.rs`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineEnding {
    Lf,
    Crlf,
    Cr,
}

impl LineEnding {
    fn text(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

#[derive(Clone, Debug)]
struct SourceLine {
    text: String,
    ending: Option<LineEnding>,
}

pub(crate) struct SourceFile {
    lines: Vec<SourceLine>,
    preferred_ending: LineEnding,
}

impl SourceFile {
    pub(crate) fn parse(contents: &str) -> Self {
        let mut lines = Vec::new();
        let mut preferred: Option<LineEnding> = None;
        let mut line_start = 0usize;
        let mut cursor = 0usize;
        let bytes = contents.as_bytes();
        while cursor < bytes.len() {
            let (ending, ending_length) =
                if bytes[cursor] == b'\r' && cursor + 1 < bytes.len() && bytes[cursor + 1] == b'\n'
                {
                    (LineEnding::Crlf, 2)
                } else if bytes[cursor] == b'\r' {
                    (LineEnding::Cr, 1)
                } else if bytes[cursor] == b'\n' {
                    (LineEnding::Lf, 1)
                } else {
                    cursor += 1;
                    continue;
                };
            if preferred.is_none() {
                preferred = Some(ending);
            }
            lines.push(SourceLine {
                text: contents[line_start..cursor].to_owned(),
                ending: Some(ending),
            });
            cursor += ending_length;
            line_start = cursor;
        }
        if line_start < bytes.len() {
            lines.push(SourceLine {
                text: contents[line_start..].to_owned(),
                ending: None,
            });
        }
        Self {
            lines,
            preferred_ending: preferred.unwrap_or(LineEnding::Lf),
        }
    }

    pub(crate) fn line_texts(&self) -> Vec<String> {
        self.lines.iter().map(|line| line.text.clone()).collect()
    }

    pub(crate) fn apply_replacements(&mut self, replacements: &[(usize, usize, Vec<String>)]) {
        let source_lines = std::mem::take(&mut self.lines);
        let mut new_lines: Vec<SourceLine> = Vec::new();
        let mut cursor = 0usize;
        let mut source_index = 0usize;

        for (start_index, old_length, new_segment) in replacements {
            let start_index = *start_index;
            let old_length = *old_length;
            let mut taken = 0usize;
            while taken < start_index.saturating_sub(source_index) && cursor < source_lines.len() {
                new_lines.push(source_lines[cursor].clone());
                cursor += 1;
                taken += 1;
            }
            let mut removed = 0usize;
            while removed < old_length && cursor < source_lines.len() {
                cursor += 1;
                removed += 1;
            }
            for text in new_segment {
                new_lines.push(SourceLine {
                    text: text.clone(),
                    ending: Some(self.preferred_ending),
                });
            }
            source_index = start_index + old_length;
        }
        while cursor < source_lines.len() {
            new_lines.push(source_lines[cursor].clone());
            cursor += 1;
        }
        for line in &mut new_lines {
            if line.ending.is_none() {
                line.ending = Some(self.preferred_ending);
            }
        }
        self.lines = new_lines;
    }

    pub(crate) fn into_contents(self) -> String {
        let mut contents = String::new();
        for line in &self.lines {
            contents.push_str(&line.text);
            if let Some(ending) = line.ending {
                contents.push_str(ending.text());
            }
        }
        contents
    }
}
