#[derive(serde::Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub source: String,
    pub content: String,
}
impl Entry {
    pub fn characters(&self) -> usize {
        self.header().chars().count() + self.content.chars().count() + 2
    }

    pub fn header(&self) -> String {
        format!("[{}] {}\nSource: {}\n", self.id, self.title, self.source)
    }
}

#[derive(Default)]
pub struct Packed {
    pub text: String,
    pub ids: Vec<String>,
    pub characters: usize,
    pub truncated: bool,
}
impl Packed {
    pub fn push(&mut self, item: Entry, budget: usize) {
        let header = item.header();
        let n = header.chars().count();
        let remaining = budget - self.characters;
        if n >= remaining {
            self.truncated = true;
            return;
        }
        self.text.push_str(&header);
        self.ids.push(item.id);
        self.characters += n;
        for c in item.content.chars().chain(['\n', '\n']) {
            if self.characters == budget {
                self.truncated = true;
                break;
            }
            self.text.push(c);
            self.characters += 1;
        }
    }
}

fn pack_group(items: Vec<Entry>, budget: usize) -> Packed {
    let mut out = Packed::default();
    for item in items {
        out.push(item, budget);
        if out.truncated {
            break;
        }
    }
    out
}

#[derive(serde::Serialize)]
pub struct Output {
    text: String,
    memory_ids: Vec<String>,
    matched_ids: Vec<String>,
    characters: usize,
    truncated: bool,
    degraded: bool,
}

// Candidate order is set by PostgreSQL. Required practices, if present,
// occupy the first slots in the profile. The 51st hit signals overflow.
pub fn pack(
    mut notes: Vec<Entry>,
    profile: Vec<Entry>,
    required: usize,
    budget: usize,
) -> Option<Output> {
    if budget > 40000 || required > profile.len() || profile.len() > 100 || notes.len() > 51 {
        return None;
    }
    let overflow = notes.len() > 50;
    notes.truncate(50);
    let length = |rows: &[Entry]| rows.iter().map(Entry::characters).sum::<usize>() + 2;
    let mut reserve = if profile.is_empty() {
        0
    } else {
        length(&profile).min(budget / 3)
    };
    if required > 0 {
        reserve = budget.min(reserve.max(length(&profile[..required])))
    }
    let mut part = pack_group(notes, budget - reserve);
    if part.truncated && part.characters > 0 && !profile.is_empty() && budget - part.characters >= 2
    {
        part.text.push_str("\n\n");
        part.characters += 2;
    }
    let tail = pack_group(profile, budget - part.characters);
    let matched = part.ids.clone();
    part.ids.extend(tail.ids);
    part.text.push_str(&tail.text);

    Some(Output {
        text: part.text,
        memory_ids: part.ids,
        matched_ids: matched,
        characters: part.characters + tail.characters,
        truncated: overflow || part.truncated || tail.truncated,
        degraded: false,
    })
}
