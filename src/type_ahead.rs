pub fn fold(text: &str) -> String {
    text.chars().map(|ch| if matches!(ch, 'İ' | 'ı') { 'i' } else { ch })
        .flat_map(char::to_lowercase).collect()
}

#[derive(Default)]
pub struct Prefix {
    text: String,
    last_input: f64,
}

impl Prefix {
    pub fn clear(&mut self) {
        self.text.clear();
    }

    pub fn find(
        &mut self,
        input: &str,
        now: f64,
        count: usize,
        selected: Option<usize>,
        matches: impl Fn(usize, &str) -> bool,
    ) -> Option<usize> {
        if now - self.last_input >= 1.0 {
            self.clear();
        }
        let input = input.chars().filter(|ch| !ch.is_control()).collect::<String>();
        let input = fold(&input);
        if input.is_empty() || (self.text.is_empty() && input.trim().is_empty()) || count == 0 {
            return None;
        }
        self.last_input = now;

        let cycle = self.text.is_empty() || (self.text == input && input.chars().count() == 1);
        if cycle {
            self.text = input;
        } else {
            self.text.push_str(&input);
        }

        let start = selected.map_or(0, |index| index + usize::from(cycle));
        (0..count).map(|offset| (start + offset) % count)
            .find(|&index| matches(index, &self.text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrows_prefix_cycles_initials_and_resets_after_a_pause() {
        let names = ["apple", "apricot", "banana", "barley", "çam"];
        let mut prefix = Prefix::default();
        let mut find = |text, time, selected| {
            prefix.find(text, time, names.len(), selected, |index, prefix| names[index].starts_with(prefix))
        };
        assert_eq!(find("A", 0.0, None), Some(0));
        assert_eq!(find("a", 0.2, Some(0)), Some(1));
        assert_eq!(find("p", 0.3, Some(1)), Some(1));
        assert_eq!(find("p", 0.4, Some(1)), Some(0));
        assert_eq!(find("B", 1.5, Some(0)), Some(2));
        assert_eq!(find("Ç", 3.0, Some(2)), Some(4));
        assert_eq!(fold("İstanbul Işık"), "istanbul işik");
    }
}
