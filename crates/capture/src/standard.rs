/// Explicitly supported library receiver families and call signatures. These never
/// introduce dependencies between project files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standard {
    Slice,
    SliceIter,
    Iterator,
    SharedOption,
    SharedPointer,
    Path,
    PathBuf,
    Display,
    Integer,
    Text,
    AtomicBool,
    Mutex,
    Condvar,
    Option,
    Result,
    Vec,
    String,
    Map,
    Set,
    OrderedMap,
    OrderedSet,
}

impl Standard {
    pub fn path(path: &str) -> Option<Self> {
        Some(match path {
            "std::sync::atomic::AtomicBool" | "core::sync::atomic::AtomicBool" => Self::AtomicBool,
            "std::path::Path" => Self::Path,
            "std::path::PathBuf" => Self::PathBuf,
            "std::rc::Rc" | "std::sync::Arc" => Self::SharedPointer,
            "std::slice::Iter" | "core::slice::Iter" => Self::SliceIter,
            "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64"
            | "i128" | "isize" => Self::Integer,
            "std::sync::Mutex" => Self::Mutex,
            "std::sync::Condvar" => Self::Condvar,
            "Option" | "std::option::Option" | "core::option::Option" => Self::Option,
            "Result" | "std::result::Result" | "core::result::Result" => Self::Result,
            "Vec" | "std::vec::Vec" => Self::Vec,
            "String" | "std::string::String" => Self::String,
            "std::collections::HashMap" => Self::Map,
            "std::collections::BTreeMap" => Self::OrderedMap,
            "std::collections::HashSet" => Self::Set,
            "std::collections::BTreeSet" => Self::OrderedSet,
            _ => return None,
        })
    }

    pub fn constructs(self, name: &str, arity: usize) -> bool {
        matches!(
            (self, name, arity),
            (Self::PathBuf, "new", 0)
                | (Self::PathBuf | Self::String, "from", 1)
                | (
                    Self::Vec
                        | Self::String
                        | Self::Map
                        | Self::Set
                        | Self::OrderedMap
                        | Self::OrderedSet,
                    "new",
                    0
                )
                | (
                    Self::Vec | Self::String | Self::Map | Self::Set,
                    "with_capacity",
                    1
                )
        )
    }

    /// The return family is known only where it follows from the signature.
    /// In particular map, collect and range indexing cannot preserve T.
    pub fn operation(
        self,
        name: &str,
        arity: usize,
        owned: bool,
        writable: bool,
    ) -> Option<Output> {
        let family = match self {
            Self::OrderedMap => Self::Map,
            Self::OrderedSet => Self::Set,
            other => other,
        };
        let output = match (family, name, arity) {
            (Self::SharedPointer | Self::String | Self::PathBuf, "clone", 0) => Output::Stop,
            (Self::AtomicBool, "load", 1)
            | (Self::AtomicBool, "store", 2)
            | (Self::Condvar, "notify_one" | "notify_all", 0) => Output::Stop,
            (Self::Mutex, "lock" | "try_lock", 0) | (Self::Condvar, "wait", 1) => {
                Output::Known(Self::Result)
            }

            (Self::Slice | Self::Vec, "iter", 0) => Output::Items,
            (Self::Slice | Self::Vec, "first" | "last", 0) => Output::First,
            (
                Self::Slice | Self::Vec,
                "contains" | "starts_with" | "ends_with" | "binary_search",
                1,
            )
            | (Self::Slice | Self::Vec, "as_ptr" | "split_first" | "split_last", 0)
            | (Self::Slice | Self::Vec, "split_at", 1) => Output::Stop,
            (Self::Vec, "as_slice", 0) => Output::Shared(Self::Slice),
            (Self::Slice | Self::Vec, "to_vec", 0) => Output::Known(Self::Vec),
            (Self::Slice | Self::Vec, "get", 1) | (Self::Map, "get", 1) => {
                Output::Known(Self::Option)
            }
            (Self::Slice | Self::Vec, "chunks" | "chunks_exact" | "windows", 1)
            | (Self::Map, "keys" | "values", 0)
            | (
                Self::Map | Self::Set | Self::Option | Self::Result | Self::SharedOption,
                "iter",
                0,
            )
            | (Self::Vec | Self::Map | Self::Set | Self::Option | Self::Result, "into_iter", 0) => {
                Output::Known(Self::Iterator)
            }
            (Self::Slice | Self::Vec | Self::String | Self::Map | Self::Set, "len", 0)
            | (Self::Vec | Self::String | Self::PathBuf, "capacity", 0) => {
                Output::Known(Self::Integer)
            }
            (Self::Slice | Self::Vec | Self::String | Self::Map | Self::Set, "is_empty", 0)
            | (Self::Map, "contains_key", 1)
            | (Self::Set, "contains", 1) => Output::Stop,
            (Self::Vec | Self::String | Self::PathBuf, "push", 1)
            | (Self::String, "push_str", 1)
            | (Self::Map, "insert", 2)
            | (Self::Set, "insert", 1)
            | (Self::Vec | Self::String | Self::Map | Self::Set | Self::PathBuf, "clear", 0)
            | (Self::Vec | Self::String, "reserve" | "truncate", 1)
            | (Self::Vec | Self::String | Self::PathBuf, "pop", 0)
                if writable =>
            {
                Output::Stop
            }

            (Self::SliceIter, "cloned" | "copied" | "rev", 0) if owned => {
                Output::Known(Self::Iterator)
            }
            (
                Self::Iterator | Self::SliceIter,
                "map" | "filter" | "filter_map" | "flat_map" | "take" | "skip" | "zip" | "chain"
                | "take_while" | "skip_while" | "inspect",
                1,
            )
            | (Self::Iterator | Self::SliceIter, "enumerate" | "flatten" | "peekable", 0)
                if owned =>
            {
                Output::Known(Self::Iterator)
            }
            (Self::Iterator | Self::SliceIter, "count", 0) if owned => Output::Known(Self::Integer),
            (Self::Iterator | Self::SliceIter, "collect" | "sum" | "product", 0)
            | (Self::Iterator | Self::SliceIter, "for_each", 1)
            | (Self::Iterator | Self::SliceIter, "fold", 2)
                if owned =>
            {
                Output::Stop
            }
            (Self::Iterator | Self::SliceIter, "next", 0)
            | (Self::Iterator | Self::SliceIter, "nth" | "find" | "position", 1)
                if writable =>
            {
                Output::Known(Self::Option)
            }

            (Self::Option | Self::SharedOption, "is_some" | "is_none", 0)
            | (Self::Result, "is_ok" | "is_err", 0) => Output::Stop,
            (
                Self::Option | Self::SharedOption | Self::Result,
                "unwrap" | "unwrap_or_default",
                0,
            )
            | (
                Self::Option | Self::SharedOption | Self::Result,
                "expect" | "unwrap_or" | "unwrap_or_else",
                1,
            ) if owned => Output::Payload,
            (Self::Result, "map_err", 1) if owned => Output::Preserve,
            (Self::Option | Self::SharedOption, "map" | "and_then", 1) if owned => {
                Output::Known(Self::Option)
            }
            (Self::Result, "map" | "and_then", 1) if owned => Output::Known(Self::Result),
            (Self::Option | Self::SharedOption | Self::Result, "map_or" | "map_or_else", 2)
                if owned =>
            {
                Output::Stop
            }
            (Self::Option | Self::SharedOption, "as_ref" | "as_deref", 0) => {
                Output::Known(Self::Option)
            }
            (Self::Result, "as_ref" | "as_deref", 0) => Output::Known(Self::Result),

            (Self::PathBuf, "as_path", 0) => Output::Shared(Self::Path),
            (Self::Path | Self::PathBuf, "display", 0) => Output::Known(Self::Display),
            (Self::Path | Self::PathBuf, "to_path_buf", 0)
            | (Self::Path | Self::PathBuf, "join" | "with_extension" | "with_file_name", 1) => {
                Output::Known(Self::PathBuf)
            }
            (
                Self::Path | Self::PathBuf,
                "file_name" | "file_stem" | "extension" | "parent" | "to_str",
                0,
            ) => Output::Known(Self::Option),
            (Self::Path | Self::PathBuf, "components" | "iter" | "ancestors", 0) => {
                Output::Known(Self::Iterator)
            }
            (
                Self::Path | Self::PathBuf,
                "is_dir" | "is_file" | "exists" | "is_absolute" | "is_relative" | "as_os_str"
                | "to_string_lossy",
                0,
            )
            | (Self::Path | Self::PathBuf, "starts_with" | "ends_with" | "strip_prefix", 1) => {
                Output::Stop
            }
            (Self::Display | Self::Integer | Self::Text | Self::String, "to_string", 0)
            | (Self::Text, "to_owned", 0) => Output::Known(Self::String),
            (Self::String, "as_str", 0) => Output::Shared(Self::Text),
            (Self::String | Self::Text, "as_bytes", 0) => Output::Shared(Self::Slice),
            (Self::String | Self::Text, "chars" | "bytes" | "lines" | "split_whitespace", 0)
            | (Self::String | Self::Text, "split", 1) => Output::Known(Self::Iterator),
            (
                Self::Integer,
                "saturating_add" | "saturating_sub" | "saturating_mul" | "wrapping_add"
                | "wrapping_sub" | "wrapping_mul",
                1,
            ) => Output::Known(Self::Integer),
            (Self::Integer, "checked_add" | "checked_sub" | "checked_mul", 1) => {
                Output::Known(Self::Option)
            }
            _ => return None,
        };
        Some(output)
    }
}

pub enum Output {
    Stop,
    Known(Standard),
    Shared(Standard),
    Items,
    First,
    Payload,
    Preserve,
}
