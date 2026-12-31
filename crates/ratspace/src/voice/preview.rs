//! Keep one inference in flight. Long recordings use a rolling audio window
//! for display only. The final pass still sees every captured sample.
use super::{Filter, SECOND, Update, clean, wav};
use anyhow::Result;

const FIRST: usize = SECOND * 2 / 5;
const WINDOW: usize = 8 * SECOND;

// Whisper normally encodes a padded 30-second clip. 512 frames cover
// 10.24 seconds, including the entire preview window and room for padding.
// Leave custom commands and the final full-quality pass alone.
pub(super) fn command(provider: &[String]) -> std::borrow::Cow<'_, [String]> {
    let binary = provider
        .first()
        .and_then(|name| std::path::Path::new(name).file_name());
    if binary != Some("whisper-cli".as_ref())
        || provider.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "-ac" | "--audio-ctx" | "-bs" | "--beam-size" | "-bo" | "--best-of" | "--"
            )
        })
    {
        return provider.into();
    }
    let mut args = provider.to_vec();
    args.extend(["-ac", "512", "-bs", "1", "-bo", "1", "-nf"].map(String::from));
    args.into()
}

pub(super) struct Preview {
    job: Option<Filter>,
    start: usize,
    end: usize,
    next: usize,
    prefix: String,
    previous: String,
}

impl Preview {
    pub fn new() -> Self {
        Self {
            job: None,
            start: 0,
            end: 0,
            next: FIRST,
            prefix: String::new(),
            previous: String::new(),
        }
    }

    pub fn pump(
        &mut self,
        provider: &[String],
        pcm: &[u8],
        speech: usize,
        send: &impl Fn(Update),
    ) -> Result<()> {
        if let Some(job) = &mut self.job {
            // Some providers reject unfinished phrases. Retry on new speech.
            let Some(result) = job.poll().unwrap_or_else(|_| Some(String::new())) else {
                return Ok(());
            };
            self.job = None;
            let duration = pcm.len().saturating_sub(self.end);
            self.next = self.end + (SECOND / 2).max(duration + duration / 2);
            let text = clean(&result);
            if !text.is_empty() {
                let revised = join(&self.prefix, &text);
                if revised != self.previous {
                    send(Update::Partial(revised.clone()));
                    self.previous = revised;
                }
            }
        }
        let end = pcm.len() & !1;
        if speech <= self.end || end < self.next {
            return Ok(());
        }
        if end - self.start > WINDOW {
            // Keep a second of overlap to avoid cutting a word at the boundary.
            self.start = self.end.saturating_sub(SECOND).max(end - WINDOW);
            self.prefix.clone_from(&self.previous);
        }
        self.end = end;
        self.job = Some(Filter::new(provider, wav(&pcm[self.start..end]), true)?);
        Ok(())
    }
}

fn join(prefix: &str, phrase: &str) -> String {
    if prefix.is_empty() {
        return phrase.to_owned();
    }
    let mut cut = prefix.len();
    let mut words = phrase.split_whitespace();
    for (i, _) in prefix
        .match_indices(' ')
        .rev()
        .map(|(i, s)| (i + 1, s))
        .chain(std::iter::once((0, "")))
        .take(12)
    {
        if words.next().is_none() {
            break;
        }
        if prefix[i..]
            .split_whitespace()
            .zip(phrase.split_whitespace())
            .all(|(a, b)| {
                let word = |c: char| c.is_ascii_punctuation();
                a.trim_matches(word)
                    .eq_ignore_ascii_case(b.trim_matches(word))
            })
        {
            cut = i;
        }
    }
    if cut == 0 {
        phrase.to_owned()
    } else {
        format!("{} {phrase}", prefix[..cut].trim_end())
    }
}

#[test]
fn overlapping_phrases_do_not_repeat_the_boundary() {
    assert_eq!(
        join("please change the tab", "the tab color"),
        "please change the tab color"
    );
    assert_eq!(join("Hello, World", "world!"), "Hello, world!");
    assert_eq!(join("one", "two"), "one two");
    assert_eq!(join("one two", "one two three"), "one two three");
}

#[test]
fn previews_start_early_and_bound_long_recordings() {
    let mut preview = Preview::new();
    let data = vec![1; SECOND * 20];
    let command = ["cat".into()];
    // A real recognizer produces text. Here only the amount of audio matters.
    preview
        .pump(&command, &data[..FIRST - 2], FIRST, &|_| {})
        .unwrap();
    assert!(preview.job.is_none());
    preview
        .pump(&command, &data[..FIRST], FIRST, &|_| {})
        .unwrap();
    assert!(preview.job.take().is_some());
    preview.pump(&command, &data, data.len(), &|_| {}).unwrap();
    assert_eq!(preview.end - preview.start, WINDOW);
}

#[test]
fn only_standard_whisper_previews_use_the_short_context() {
    let args = ["/bin/whisper-cli", "-f", "-"].map(String::from);
    assert!(command(&args).contains(&"-ac".to_owned()));
    for custom in [
        ["my-provider", "-f", "-"],
        ["whisper-cli", "--audio-ctx", "1024"],
    ] {
        let custom = custom.map(String::from);
        assert_eq!(command(&custom).as_ref(), &custom);
    }
}
