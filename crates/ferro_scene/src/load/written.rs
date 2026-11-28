//! A RON value of a content file together with its scanned structure: the fields, map entries
//! and list items of the value as slices of the whole file, and positions for diagnostics.

use ferro_core::{
    Diagnostic, RonField, RonNode, RonShape, RonSlice, SourceMap, TextPos, field_path,
};

/// A value written in a content file and the structure the scanner found in it.
pub(crate) struct Written<'t> {
    slice: RonSlice<'t>,
    map: SourceMap<'t>,
}

/// One `key: value` entry of a map field.
pub(crate) struct Entry<'t> {
    /// The key as text (a string's content).
    pub(crate) key: String,
    /// Where the key is written in the file.
    pub(crate) key_pos: TextPos,
    /// Field path of the key (`entities[1].components.Health`).
    pub(crate) path: String,
    /// The value.
    pub(crate) value: RonSlice<'t>,
}

impl<'t> Written<'t> {
    /// Scans `slice`.
    pub(crate) fn new(slice: RonSlice<'t>) -> Self {
        let map = SourceMap::new(slice.source());
        Self { slice, map }
    }

    /// The value itself.
    pub(crate) fn slice(&self) -> &RonSlice<'t> {
        &self.slice
    }

    /// Name of the file, as diagnostics show it.
    pub(crate) fn file(&self) -> &'t str {
        self.slice.file()
    }

    /// The field `name` of the value (a struct), if written.
    fn root_field(&self, name: &str) -> Option<&RonField> {
        match &self.map.root()?.shape {
            RonShape::Struct(fields) => fields.iter().find(|field| field.name == name),
            _ => None,
        }
    }

    /// `node` (offsets relative to this value) as a slice of the file at `path`.
    fn sub(&self, node: &RonNode, path: String) -> Option<RonSlice<'t>> {
        let base = self.slice.range().start;
        RonSlice::new(
            self.slice.file(),
            self.slice.document_text(),
            base + node.start..base + node.end,
            path,
        )
    }

    /// The value of the field `name`, if written.
    pub(crate) fn field(&self, name: &str) -> Option<RonSlice<'t>> {
        let value = self.root_field(name)?.value.as_ref()?;
        self.sub(value, field_path::join_key(self.slice.path(), name))
    }

    /// The entries of the map in field `name`, in written order (duplicates included).
    pub(crate) fn entries(&self, name: &str) -> Vec<Entry<'t>> {
        let Some(RonNode {
            shape: RonShape::Map(entries),
            ..
        }) = self.root_field(name).and_then(|field| field.value.as_ref())
        else {
            return Vec::new();
        };
        let prefix = field_path::join_key(self.slice.path(), name);
        entries
            .iter()
            .filter_map(|entry| {
                let key = entry.key_text.clone()?;
                let path = field_path::join_key(&prefix, &key);
                let value = self.sub(entry.value.as_ref()?, path.clone())?;
                Some(Entry {
                    key_pos: self.slice.position_of(entry.key.start),
                    key,
                    path,
                    value,
                })
            })
            .collect()
    }

    /// The items of the list in field `name`, in order.
    pub(crate) fn items(&self, name: &str) -> Vec<RonSlice<'t>> {
        let Some(RonNode {
            shape: RonShape::List(items),
            ..
        }) = self.root_field(name).and_then(|field| field.value.as_ref())
        else {
            return Vec::new();
        };
        let prefix = field_path::join_key(self.slice.path(), name);
        items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| self.sub(item, field_path::join_index(&prefix, index)))
            .collect()
    }

    /// Whether `relative` (a field path inside the value) is written.
    pub(crate) fn has(&self, relative: &str) -> bool {
        self.map.find(relative).is_some()
    }

    /// Where the value at `relative` starts in the file, or the nearest written field that
    /// contains it.
    pub(crate) fn value_pos(&self, relative: &str) -> TextPos {
        match self
            .map
            .find(relative)
            .and_then(|location| location.value_bytes)
        {
            Some(bytes) => self.slice.position_of(bytes.start),
            None => self.slice.locate(relative),
        }
    }

    /// `diagnostic` at the value of `relative`, with the file and the full field path.
    pub(crate) fn at_value(&self, diagnostic: Diagnostic, relative: &str) -> Diagnostic {
        let pos = self.value_pos(relative);
        let diagnostic = diagnostic
            .in_file(self.slice.file())
            .at(pos.line, pos.column);
        let field = field_path::join(self.slice.path(), relative);
        if field.is_empty() {
            diagnostic
        } else {
            diagnostic.field(field)
        }
    }
}

impl Entry<'_> {
    /// `diagnostic` at the key of the entry, with the file and the entry's field path.
    pub(crate) fn at_key(&self, diagnostic: Diagnostic) -> Diagnostic {
        diagnostic
            .in_file(self.value.file())
            .at(self.key_pos.line, self.key_pos.column)
            .field(self.path.clone())
    }
}
