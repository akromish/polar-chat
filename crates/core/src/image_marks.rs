use std::ops::Range;

const OPENS: &str = "[Image ";

pub const MARKS_EXPLAINED: &str =
    "[Image N] in this message is the place where the user put attached image N.";

pub fn image_mark(number: usize) -> String {
    format!("{OPENS}{number}]")
}

pub fn image_marks(text: &str, images: usize) -> Vec<(Range<usize>, usize)> {
    let places = text.match_indices(OPENS).filter_map(|(start, _)| {
        let digits = start + OPENS.len();
        let end = digits + text[digits..].find(']')?;
        let number = text[digits..end].parse().ok()?;
        let is_mark = (1..=images).contains(&number) && text[start..=end] == image_mark(number);
        is_mark.then_some((start..end + 1, number))
    });
    places.collect()
}

pub fn renumbered(text: &str, images: usize, moved: impl Fn(usize) -> Option<usize>) -> String {
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for (place, number) in image_marks(text, images) {
        result.push_str(&text[copied..place.start]);
        copied = place.end;
        match moved(number) {
            Some(number) => result.push_str(&image_mark(number)),
            None => {
                let is_parted = result.is_empty() || result.ends_with(char::is_whitespace);
                if is_parted && text[copied..].starts_with(' ') {
                    copied += 1;
                }
            }
        }
    }
    result.push_str(&text[copied..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_only_one_if_its_image_is_attached() {
        let text = "[Image 2] and [Image 1], not [Image 3], [Image 0], [Image 01] or [Image one]";
        let found: Vec<_> = image_marks(text, 2)
            .into_iter()
            .map(|(place, number)| (&text[place], number))
            .collect();
        assert_eq!(found, [("[Image 2]", 2), ("[Image 1]", 1)]);
        assert_eq!(image_marks("[Image 1", 1), []);
    }

    #[test]
    fn marks_follow_their_images_when_one_is_taken_away() {
        let without_first = |number| match number {
            1 => None,
            later => Some(later - 1),
        };
        assert_eq!(
            renumbered("Like [Image 1] but as [Image 2].", 2, without_first),
            "Like but as [Image 1]."
        );
        assert_eq!(renumbered("[Image 1] first", 1, |_| None), "first");
        assert_eq!(renumbered("See [Image 1].", 1, |_| None), "See .");
        assert_eq!(
            renumbered("é [Image 1]", 1, |number| Some(number + 2)),
            "é [Image 3]"
        );
    }
}
