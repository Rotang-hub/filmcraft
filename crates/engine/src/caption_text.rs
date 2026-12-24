//! Fork: the text of a template caption, and putting a new text in it without moving the styles of
//! its characters (a red word stays the red word when a typo is fixed anywhere in the line).

use filmcraft_project::char_keys::{runs_of, set_runs};
use filmcraft_project::gtemplate::{ControlKind, layer_uid};
use filmcraft_project::keyframe::{Param, ParamValue};
use filmcraft_project::{CharStyle, EffectInstance, StyleRun, TrackItem, graphic};

/// The most character pairs compared to line two texts up (captions are a few dozen characters).
const MAX_PAIRS: usize = 4_000_000;

/// The text property of a template graphic: (effect index, parameter).
pub(crate) fn text_slot(it: &TrackItem) -> Option<(usize, String)> {
    let link = it.graphic.as_ref()?.template.as_ref()?;
    let c = link.controls.iter().find(|c| c.kind == ControlKind::Text)?;
    let ei = it.effects.iter().position(|e| graphic::is_layer(e) && layer_uid(e) == c.layer)?;
    Some((ei, c.param.clone()))
}

/// Put `new` in the text property `param`; false when it already says so.
pub(crate) fn set_text(e: &mut EffectInstance, param: &str, new: &str) -> bool {
    let old = match e.params.get(param).map(|p| &p.value) {
        Some(ParamValue::Text(t)) => t.clone(),
        _ => String::new(),
    };
    if old == new {
        return false;
    }
    if param == "text" && !runs_of(e).is_empty() {
        let runs = carry_styles(&old, new, runs_of(e));
        set_runs(e, runs);
    }
    e.params.insert(param.to_string(), Param::new(ParamValue::Text(new.to_string())));
    true
}

/// The styles of `old`'s characters on the same characters of `new`, wherever in the text it
/// changed ([`filmcraft_project::graphic_design::adjust_runs`] follows one change, as typing makes).
///
/// The texts are lined up on their longest common subsequence. A character put in place of another
/// takes its style; one put in between takes the style around it, and at a style's edge stays
/// outside. When less than half of the longer text is left the words are other words: they keep a
/// style the whole old text shared, and lose any other.
pub(crate) fn carry_styles(old: &str, new: &str, runs: &[StyleRun]) -> Vec<StyleRun> {
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let style = |i: usize| filmcraft_project::graphic_design::char_style_at(runs, i);
    let styles: Vec<CharStyle> = (0..a.len()).map(style).collect();
    let whole = |s: &CharStyle| if b.is_empty() || s.is_empty() { Vec::new() } else { vec![StyleRun { start: 0, end: b.len(), style: s.clone() }] };
    if let Some(first) = styles.first()
        && styles.iter().all(|s| s == first)
    {
        return whole(first);
    }
    let pairs = common(&a, &b);
    if pairs.len() * 2 < a.len().max(b.len()) {
        return Vec::new();
    }
    let mut out: Vec<CharStyle> = Vec::with_capacity(b.len());
    // each stretch between two kept characters, and the kept one after it
    let (mut i0, mut j0) = (0, 0);
    for (i, j) in pairs.into_iter().chain([(a.len(), b.len())]) {
        let (gone, put) = (i - i0, j - j0);
        for k in 0..put {
            out.push(if gone > 0 {
                styles[i0 + k * gone / put].clone()
            } else {
                match (i0.checked_sub(1).map(|p| &styles[p]), styles.get(i)) {
                    (Some(before), Some(after)) if before == after => before.clone(),
                    _ => CharStyle::default(),
                }
            });
        }
        out.extend(styles.get(i).cloned());
        (i0, j0) = (i + 1, j + 1);
    }
    let runs: Vec<StyleRun> = out.into_iter().enumerate().map(|(i, style)| StyleRun { start: i, end: i + 1, style }).collect();
    filmcraft_project::graphic_design::normalize_runs(&runs, b.len())
}

/// The index pairs of a longest common subsequence of `a` and `b`, in order (for two very long
/// texts, of the ends they share).
fn common(a: &[char], b: &[char]) -> Vec<(usize, usize)> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out: Vec<(usize, usize)> = (0..head).map(|i| (i, i)).collect();
    if ma.len().saturating_mul(mb.len()) <= MAX_PAIRS {
        // length of the common subsequence of ma[i..] and mb[j..]
        let w = mb.len() + 1;
        let mut len = vec![0u32; (ma.len() + 1) * w];
        for i in (0..ma.len()).rev() {
            for j in (0..mb.len()).rev() {
                len[i * w + j] = if ma[i] == mb[j] { len[(i + 1) * w + j + 1] + 1 } else { len[(i + 1) * w + j].max(len[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < ma.len() && j < mb.len() {
            if ma[i] == mb[j] {
                out.push((head + i, head + j));
                (i, j) = (i + 1, j + 1);
            } else if len[(i + 1) * w + j] >= len[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    out.extend((0..tail).map(|k| (a.len() - tail + k, b.len() - tail + k)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn red() -> CharStyle {
        CharStyle { fill: Some([1.0, 0.0, 0.0, 1.0]), ..Default::default() }
    }

    /// `text` with the characters between `[` and `]` red.
    fn marked(text: &str) -> (String, Vec<StyleRun>) {
        let (mut out, mut runs, mut start) = (String::new(), Vec::new(), None);
        for c in text.chars() {
            match c {
                '[' => start = Some(out.chars().count()),
                ']' => runs.extend(start.take().map(|s| StyleRun { start: s, end: out.chars().count(), style: red() })),
                c => out.push(c),
            }
        }
        (out, runs)
    }

    #[test]
    fn styles_stay_on_their_words_wherever_the_text_changes() {
        for (old, new) in [
            // a space added before the word, and after it
            ("오늘은[아웃백]에 가요", "오늘은 [아웃백]에 가요"),
            ("[아웃백]에가요", "[아웃백]에 가요"),
            ("오늘은 [아웃백] 가요", "오늘은 [아웃백]에 가요"),
            // both sides of the word at once
            ("지금 까지 없던 [새로운 죽는 방법]을 추가해볼겁니다", "지금까지 없던 [새로운 죽는 방법]을 추가해 볼 겁니다"),
            // a typo inside the word, and at its last letter
            ("없던 [새로은 죽는 방벚]을 추가", "없던 [새로운 죽는 방법]을 추가"),
            ("[Dirve] by night, [slowly]", "[Drive] by night, very [slowly]"),
            // nothing is left of the word
            ("이건 [진짜] 좋은 노래예요", "이건 좋은 노래예요"),
            // one style over the whole text covers any new text
            ("[(자막)]", "[안녕하세요 여러분]"),
        ] {
            let ((a, runs), (b, want)) = (marked(old), marked(new));
            assert_eq!(carry_styles(&a, &b, &runs), want, "{old} → {new}");
        }
        // other words: the red word is gone, not two red letters somewhere else
        let (a, runs) = marked("지금까지 없던 [새로운 죽는] 방법");
        assert!(carry_styles(&a, "아 그래서 이제 새로 시작합니다 여러분", &runs).is_empty());
        assert!(carry_styles(&a, "", &runs).is_empty());
    }
}
