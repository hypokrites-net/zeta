//! What a shell in another process has of the line editor: the widgets and the
//! key maps, as the copy that zsh forks.
use super::Keymaps;
use crate::{
    Shared, Shell,
    jobs::{read_field, read_number, write_field},
};
use std::{collections::BTreeMap, io};

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Carried {
    keymaps: Keymaps,
    widgets: Shared<BTreeMap<String, Vec<u8>>>,
    completion: Shared<BTreeMap<String, (String, Vec<u8>)>>,
    links: Shared<BTreeMap<String, Option<String>>>,
}

pub(super) fn write_number(out: &mut Vec<u8>, number: usize) -> io::Result<()> {
    let number = u32::try_from(number).map_err(io::Error::other)?;
    out.extend(number.to_le_bytes());
    Ok(())
}

pub(super) fn read_text(input: &mut &[u8]) -> io::Result<String> {
    String::from_utf8(read_field(input)?.to_vec()).map_err(io::Error::other)
}

impl Carried {
    /// Only shares the tables with the shell.
    pub(crate) fn capture(sh: &Shell<'_>) -> Self {
        Self {
            keymaps: sh.keymaps.clone(),
            widgets: sh.widgets.clone(),
            completion: sh.completion_widgets.clone(),
            links: sh.widget_links.clone(),
        }
    }

    /// Nothing, for a shell that never used any of it.
    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        let mut out = vec![];
        if *self == Self::default() {
            return Ok(out);
        }
        write_number(&mut out, self.widgets.len())?;
        for (name, function) in self.widgets.iter() {
            write_field(&mut out, name.as_bytes())?;
            write_field(&mut out, function)?;
        }
        write_number(&mut out, self.completion.len())?;
        for (name, (base, function)) in self.completion.iter() {
            for text in [name.as_bytes(), base.as_bytes(), function] {
                write_field(&mut out, text)?;
            }
        }
        write_number(&mut out, self.links.len())?;
        for (name, target) in self.links.iter() {
            write_field(&mut out, name.as_bytes())?;
            write_number(&mut out, usize::from(target.is_some()))?;
            write_field(&mut out, target.as_deref().unwrap_or("").as_bytes())?;
        }
        self.keymaps.encode(&mut out)?;
        Ok(out)
    }

    pub(crate) fn restore(sh: &mut Shell<'_>, mut input: &[u8]) -> io::Result<()> {
        if input.is_empty() {
            return Ok(());
        }
        let input = &mut input;
        let mut widgets = BTreeMap::new();
        for _ in 0..read_number(input)? {
            widgets.insert(read_text(input)?, read_field(input)?.to_vec());
        }
        let mut completion = BTreeMap::new();
        for _ in 0..read_number(input)? {
            let name = read_text(input)?;
            completion.insert(name, (read_text(input)?, read_field(input)?.to_vec()));
        }
        let mut links = BTreeMap::new();
        for _ in 0..read_number(input)? {
            let name = read_text(input)?;
            let linked = read_number(input)? != 0;
            links.insert(name, linked.then_some(read_text(input)?));
        }
        sh.widgets = Shared::new(widgets);
        sh.completion_widgets = Shared::new(completion);
        sh.widget_links = Shared::new(links);
        if let Some(keymaps) = Keymaps::decode(input)? {
            sh.keymaps = keymaps;
        }
        Ok(())
    }
}
