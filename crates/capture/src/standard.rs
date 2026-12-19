/// Explicitly supported library receiver families and call signatures. These never
/// introduce dependencies between project files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standard {
    Tuple,
    Dynamic,
    Any,
    Entry,
    Formatter,
    DebugStruct,
    DebugTuple,
    DebugList,
    DebugSet,
    DebugMap,
    Metadata,
    SystemTime,
    AtomicCount,
    SharedResult,
    Float,
    Float32,
    FloatLiteral,
    ConstPtr,
    MutPtr,
    Instant,
    Duration,
    RefCell,
    RefGuard,
    RefMut,
    Slice,
    SliceIter,
    SplitSlice,
    Character,
    PathComponent,
    VecIter,
    BoundItems,
    Enumerated { shared: bool },
    IndexedPair { shared: bool },
    IndexValue,
    Peekable,
    Boxed,
    Writer,
    MapIter,
    OsStr,
    CowText,
    Iterator,
    SharedOption,
    SharedPointer,
    Path,
    PathBuf,
    Display,
    Integer,
    SignedInteger,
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
            "str" => Self::Text,
            "char" => Self::Character,
            "Box" | "std::boxed::Box" => Self::Boxed,
            "std::fmt::Formatter" | "core::fmt::Formatter" => Self::Formatter,
            "std::fmt::DebugStruct" | "core::fmt::DebugStruct" => Self::DebugStruct,
            "std::fmt::DebugTuple" | "core::fmt::DebugTuple" => Self::DebugTuple,
            "std::fmt::DebugMap" | "core::fmt::DebugMap" => Self::DebugMap,
            "std::fmt::DebugSet" | "core::fmt::DebugSet" => Self::DebugSet,
            "std::fmt::DebugList" | "core::fmt::DebugList" => Self::DebugList,
            "std::fs::Metadata" => Self::Metadata,
            "std::fs::File" | "std::io::Stdout" => Self::Writer,
            "std::time::SystemTime" => Self::SystemTime,
            "std::sync::atomic::AtomicUsize" | "core::sync::atomic::AtomicUsize" => {
                Self::AtomicCount
            }
            "f32" => Self::Float32,
            "f64" => Self::Float,
            "std::time::Instant" => Self::Instant,
            "std::time::Duration" | "core::time::Duration" => Self::Duration,
            "std::cell::RefCell" | "core::cell::RefCell" => Self::RefCell,
            "std::cell::Ref" | "core::cell::Ref" => Self::RefGuard,
            "std::cell::RefMut" | "core::cell::RefMut" => Self::RefMut,
            "std::path::Path" => Self::Path,
            "std::ffi::OsStr" => Self::OsStr,
            "std::path::PathBuf" => Self::PathBuf,
            "std::rc::Rc" | "std::sync::Arc" => Self::SharedPointer,
            "std::slice::Iter" | "core::slice::Iter" => Self::SliceIter,
            "u8" | "u16" | "u32" | "u64" | "u128" | "usize" => Self::Integer,
            "i8" | "i16" | "i32" | "i64" | "i128" | "isize" => Self::SignedInteger,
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
            (Self::Instant | Self::SystemTime, "now", 0)
                | (Self::Duration, "new", 2)
                | (
                    Self::Duration,
                    "from_secs"
                        | "from_millis"
                        | "from_micros"
                        | "from_nanos"
                        | "from_secs_f32"
                        | "from_secs_f64",
                    1
                )
                | (Self::RefCell, "new", 1)
                | (Self::PathBuf, "new", 0)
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
            Self::Float32 => Self::Float,
            Self::CowText
                if matches!(
                    name,
                    "replace"
                        | "to_ascii_lowercase"
                        | "to_ascii_uppercase"
                        | "starts_with"
                        | "ends_with"
                        | "contains"
                        | "repeat"
                ) =>
            {
                Self::Text
            }
            Self::SliceIter | Self::VecIter | Self::Enumerated { .. }
                if owned && arity == 1 && matches!(name, "take" | "skip" | "filter") =>
            {
                return Some(Output::Preserve)
            }
            Self::Iterator if name == "peekable" && arity == 0 && owned => {
                return Some(Output::Carry(Self::Peekable))
            }
            Self::Iterator | Self::Peekable | Self::VecIter
                if writable && matches!((name, arity), ("next", 0) | ("nth", 1)) =>
            {
                return Some(Output::Carry(Self::Option))
            }
            Self::SliceIter if writable && matches!((name, arity), ("next", 0) | ("nth", 1)) => {
                return Some(Output::Carry(Self::SharedOption))
            }
            Self::MapIter if name == "next" && arity == 0 && writable => {
                return Some(Output::Carry(Self::Option))
            }
            Self::VecIter | Self::SliceIter if name == "enumerate" && arity == 0 && owned => {
                return Some(Output::Carry(Self::Enumerated {
                    shared: self == Self::SliceIter,
                }));
            }
            Self::Peekable if name == "peek" && arity == 0 && writable => {
                return Some(Output::Known(Self::Option))
            }
            Self::SignedInteger if name == "unsigned_abs" && arity == 0 => {
                return Some(Output::Known(Self::Integer))
            }
            Self::IndexValue | Self::SignedInteger => Self::Integer,
            Self::MapIter | Self::VecIter | Self::Enumerated { .. } | Self::Peekable => {
                Self::Iterator
            }
            other => other,
        };
        let output = match (family, name, arity) {
            // Raw pointer methods have no bearing on the type of the
            // pointee. Reading ends the chain; a cast retains mutability.
            (
                Self::ConstPtr | Self::MutPtr,
                "add" | "sub" | "offset" | "wrapping_add" | "wrapping_sub" | "wrapping_offset",
                1,
            ) => Output::Preserve,
            (Self::ConstPtr | Self::MutPtr, "cast", 0) => Output::Known(self),
            (Self::ConstPtr | Self::MutPtr, "is_null" | "read" | "read_unaligned", 0)
            | (Self::MutPtr, "write" | "write_unaligned", 1) => Output::Stop,
            (Self::Any, "downcast_ref", 0) => Output::Known(Self::Option),
            (Self::Any, "downcast_mut", 0) if writable => Output::Known(Self::Option),
            (Self::Any, "is", 0) => Output::Stop,
            (Self::Formatter, "write_str" | "write_fmt", 1) if writable => {
                Output::Known(Self::Result)
            }
            (Self::Formatter, "debug_struct", 1) if writable => Output::Known(Self::DebugStruct),
            (Self::Formatter, "debug_tuple", 1) if writable => Output::Known(Self::DebugTuple),
            (Self::Formatter, "debug_list", 0) if writable => Output::Known(Self::DebugList),
            (Self::Formatter, "debug_set", 0) if writable => Output::Known(Self::DebugSet),
            (Self::Formatter, "debug_map", 0) if writable => Output::Known(Self::DebugMap),
            (Self::DebugStruct, "field", 2)
            | (Self::DebugTuple, "field", 1)
            | (Self::DebugList | Self::DebugSet, "entry", 1)
            | (Self::DebugMap, "entry", 2)
            | (Self::DebugList | Self::DebugSet | Self::DebugMap, "entries", 1)
                if writable =>
            {
                Output::Mutable(self)
            }
            (
                Self::DebugStruct
                | Self::DebugTuple
                | Self::DebugMap
                | Self::DebugSet
                | Self::DebugList,
                "finish" | "finish_non_exhaustive",
                0,
            ) if writable => Output::Known(Self::Result),
            (Self::SystemTime, "checked_add" | "checked_sub", 1) => {
                Output::Nested(Self::Option, Self::SystemTime, false)
            }
            (Self::Metadata, "len", 0) => Output::Known(Self::Integer),
            (
                Self::Metadata,
                "is_dir" | "is_file" | "is_symlink" | "file_type" | "permissions",
                0,
            ) => Output::Stop,
            (Self::Metadata, "created" | "modified" | "accessed", 0) => {
                Output::Nested(Self::Result, Self::SystemTime, false)
            }
            (Self::SystemTime, "duration_since", 1) | (Self::SystemTime, "elapsed", 0) => {
                Output::Nested(Self::Result, Self::Duration, false)
            }
            (Self::AtomicCount, "load", 1)
            | (Self::AtomicCount, "fetch_add" | "fetch_sub" | "swap", 2) => {
                Output::Known(Self::Integer)
            }
            (Self::AtomicCount, "store", 2) => Output::Stop,
            (Self::Instant, "elapsed", 0)
            | (Self::Instant, "duration_since" | "saturating_duration_since", 1) => {
                Output::Known(Self::Duration)
            }
            (Self::Duration, "as_secs" | "as_millis" | "as_micros" | "as_nanos", 0) => {
                Output::Known(Self::Integer)
            }
            (Self::Duration, "as_secs_f32", 0) => Output::Known(Self::Float32),
            (Self::Duration, "as_secs_f64", 0) => Output::Known(Self::Float),
            (Self::RefCell, "borrow", 0) => Output::Guard,
            (Self::RefCell, "borrow_mut", 0) => Output::Carry(Self::RefMut),
            (Self::RefCell, "replace", 1) => Output::Stop,
            (Self::Float, "min" | "max" | "powf" | "powi" | "log" | "rem_euclid", 1)
            | (Self::Float, "clamp" | "mul_add", 2)
            | (
                Self::Float,
                "abs" | "sqrt" | "round" | "ceil" | "floor" | "exp" | "ln" | "log2" | "log10"
                | "trunc" | "fract",
                0,
            ) => Output::Known(self),
            (
                Self::Float,
                "is_finite" | "is_infinite" | "is_nan" | "is_sign_negative" | "is_sign_positive",
                0,
            ) => Output::Stop,
            (Self::Integer, "min" | "max", 1) | (Self::Integer, "clamp", 2) if owned => {
                Output::Known(Self::Integer)
            }
            (
                Self::Text | Self::String,
                "to_ascii_lowercase" | "to_ascii_uppercase" | "to_lowercase" | "to_uppercase",
                0,
            )
            | (Self::Text | Self::String, "replace", 2) => Output::Known(Self::String),
            (Self::Text | Self::String, "trim" | "trim_start" | "trim_end", 0) => {
                Output::Shared(Self::Text)
            }
            (Self::Text | Self::String, "repeat", 1) => Output::Known(Self::String),
            (
                Self::Character,
                "is_lowercase" | "is_uppercase" | "is_alphabetic" | "is_alphanumeric"
                | "is_whitespace" | "is_numeric" | "is_ascii" | "is_ascii_digit",
                0,
            ) => Output::Stop,
            (Self::Character, "to_ascii_uppercase" | "to_ascii_lowercase", 0) => {
                Output::Known(Self::Character)
            }
            (Self::Text | Self::String, "starts_with" | "ends_with" | "contains", 1)
            | (Self::Text | Self::String, "split_at", 1) => Output::Stop,
            (
                Self::Text | Self::String,
                "find" | "rfind" | "strip_prefix" | "strip_suffix" | "split_once",
                1,
            ) => Output::Known(Self::Option),
            (Self::Text | Self::String, "char_indices", 0) => Output::Known(Self::Iterator),
            (Self::Iterator | Self::SliceIter, "max" | "min" | "last", 0) if owned => {
                Output::Known(Self::Option)
            }
            (
                Self::Iterator | Self::SliceIter,
                "max_by" | "min_by" | "max_by_key" | "min_by_key" | "reduce",
                1,
            ) if owned => Output::Known(Self::Option),
            (Self::Iterator | Self::SliceIter, "any" | "all", 1) if writable => Output::Stop,
            (Self::Option | Self::SharedOption, "is_some_and" | "is_none_or", 1)
            | (Self::Result | Self::SharedResult, "is_ok_and" | "is_err_and", 1)
                if owned =>
            {
                Output::Stop
            }
            (Self::Option, "ok_or_else" | "ok_or", 1) if owned => Output::Carry(Self::Result),
            (Self::SharedOption, "ok_or_else" | "ok_or", 1) if owned => {
                Output::Carry(Self::SharedResult)
            }
            (Self::Result, "ok", 0) if owned => Output::Carry(Self::Option),
            (Self::SharedResult, "ok", 0) if owned => Output::Carry(Self::SharedOption),
            (Self::Result | Self::SharedResult, "err", 0) if owned => Output::Known(Self::Option),
            (Self::Option | Self::SharedOption, "take", 0) if writable => Output::Preserve,
            (Self::Option | Self::SharedOption, "as_mut", 0) if writable => {
                Output::Known(Self::Option)
            }
            (Self::Slice | Self::Vec, "get_mut", 1) if writable => Output::Known(Self::Option),
            (Self::Slice | Self::Vec, "iter_mut", 0) if writable => Output::Known(Self::Iterator),
            (Self::Vec | Self::String | Self::PathBuf, "clone", 0) if owned => Output::Preserve,
            (Self::SharedPointer | Self::Vec | Self::String | Self::PathBuf, "clone", 0) => {
                Output::Stop
            }
            (Self::AtomicBool, "load", 1)
            | (Self::AtomicBool, "store", 2)
            | (Self::Condvar, "notify_one" | "notify_all", 0) => Output::Stop,
            (Self::Mutex, "lock" | "try_lock", 0) | (Self::Condvar, "wait", 1) => {
                Output::Known(Self::Result)
            }

            (Self::Boxed, "as_ref", 0) => Output::Stop,
            (Self::Boxed, "as_mut", 0) if writable => Output::Stop,
            (Self::Vec, "into_iter", 0) if owned => Output::Carry(Self::VecIter),
            (Self::Slice | Self::Vec, "iter", 0) => Output::Items,
            (Self::Slice | Self::Vec, "first" | "last", 0) => Output::First,
            (
                Self::Slice | Self::Vec,
                "contains" | "starts_with" | "ends_with" | "binary_search",
                1,
            )
            | (Self::Slice | Self::Vec, "as_ptr" | "split_first" | "split_last", 0) => Output::Stop,
            (Self::Slice | Self::Vec, "split_at", 1) => Output::Carry(Self::SplitSlice),
            (Self::Vec, "as_slice", 0) => Output::Shared(Self::Slice),
            (Self::Slice | Self::Vec, "to_vec", 0) => Output::Known(Self::Vec),
            (Self::Map, "iter", 0) => Output::Carry(Self::MapIter),
            (Self::Map, "values", 0) => Output::Carry(Self::SliceIter),
            (Self::Map, "get", 1) => Output::First,
            (Self::Map, "entry", 1) if writable => Output::Carry(Self::Entry),
            (Self::Entry, "and_modify", 1) if owned => Output::Preserve,
            (Self::Entry, "or_insert" | "or_insert_with" | "or_insert_with_key", 1)
            | (Self::Entry, "or_default", 0)
                if owned =>
            {
                Output::MutablePayload
            }
            (Self::Vec | Self::Map | Self::Set, "retain", 1) if writable => Output::Stop,
            (Self::Slice | Self::Vec, "get", 1) => Output::Known(Self::Option),
            (Self::Slice | Self::Vec, "chunks" | "chunks_exact" | "windows", 1)
            | (Self::Map, "keys", 0)
            | (Self::Set | Self::Option | Self::Result | Self::SharedOption, "iter", 0)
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
            | (Self::Map | Self::Vec, "insert", 2)
            | (Self::Vec, "append" | "extend", 1)
            | (Self::Set, "insert", 1)
            | (Self::Vec | Self::String | Self::Map | Self::Set | Self::PathBuf, "clear", 0)
            | (Self::Vec | Self::String, "reserve" | "truncate", 1)
            | (Self::Vec | Self::String | Self::PathBuf, "pop", 0)
                if writable =>
            {
                Output::Stop
            }

            (Self::Iterator | Self::SliceIter, "peekable", 0) if owned => {
                Output::Known(Self::Peekable)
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
            | (Self::Iterator | Self::SliceIter, "enumerate" | "flatten", 0)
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
            | (Self::Result | Self::SharedResult, "is_ok" | "is_err", 0) => Output::Stop,
            (
                Self::Option | Self::SharedOption | Self::Result | Self::SharedResult,
                "unwrap" | "unwrap_or_default",
                0,
            )
            | (
                Self::Option | Self::SharedOption | Self::Result | Self::SharedResult,
                "expect" | "unwrap_or" | "unwrap_or_else",
                1,
            ) if owned => Output::Payload,
            (Self::Result | Self::SharedResult, "map_err", 1) if owned => Output::Preserve,
            (Self::Option | Self::SharedOption, "map" | "and_then", 1) if owned => {
                Output::Known(Self::Option)
            }
            (Self::Result | Self::SharedResult, "map" | "and_then", 1) if owned => {
                Output::Known(Self::Result)
            }
            (
                Self::Option | Self::SharedOption | Self::Result | Self::SharedResult,
                "map_or" | "map_or_else",
                2,
            ) if owned => Output::Stop,
            (Self::Option, "as_ref", 0) => Output::Carry(Self::SharedOption),
            (Self::Result, "as_ref", 0) => Output::Carry(Self::SharedResult),
            (Self::Option | Self::SharedOption, "as_ref" | "as_deref", 0) => {
                Output::Known(Self::Option)
            }
            (Self::Result, "as_deref", 0) | (Self::SharedResult, "as_ref" | "as_deref", 0) => {
                Output::Known(Self::Result)
            }

            (Self::Path | Self::PathBuf, "parent", 0) => {
                Output::Nested(Self::Option, Self::Path, true)
            }
            (Self::Path | Self::PathBuf, "metadata" | "symlink_metadata", 0) => {
                Output::Nested(Self::Result, Self::Metadata, false)
            }
            (Self::Path | Self::PathBuf | Self::OsStr, "to_string_lossy", 0) => {
                Output::Known(Self::CowText)
            }
            (Self::CowText, "into_owned", 0) if owned => Output::Known(Self::String),
            (Self::OsStr, "as_encoded_bytes", 0) => Output::Shared(Self::Slice),
            (Self::Path | Self::PathBuf | Self::PathComponent, "as_os_str", 0) => {
                Output::Shared(Self::OsStr)
            }
            (Self::OsStr | Self::Path | Self::PathBuf, "to_str", 0) => {
                Output::Nested(Self::Option, Self::Text, true)
            }
            (Self::PathBuf, "as_path", 0) => Output::Shared(Self::Path),
            (Self::Path | Self::PathBuf, "display", 0) => Output::Known(Self::Display),
            (Self::Path | Self::PathBuf, "to_path_buf", 0)
            | (Self::Path | Self::PathBuf, "join" | "with_extension" | "with_file_name", 1) => {
                Output::Known(Self::PathBuf)
            }
            (Self::Path | Self::PathBuf, "file_name" | "file_stem" | "extension", 0) => {
                Output::Nested(Self::Option, Self::OsStr, true)
            }
            (Self::Path | Self::PathBuf, "components", 0) => {
                Output::Nested(Self::Iterator, Self::PathComponent, false)
            }
            (Self::Path | Self::PathBuf, "iter", 0) => {
                Output::Nested(Self::Iterator, Self::OsStr, true)
            }
            (Self::Path | Self::PathBuf, "ancestors", 0) => {
                Output::Nested(Self::Iterator, Self::Path, true)
            }
            (Self::Path | Self::PathBuf, "strip_prefix", 1) => {
                Output::Nested(Self::Result, Self::Path, true)
            }
            (
                Self::Path | Self::PathBuf,
                "is_dir" | "is_file" | "exists" | "is_absolute" | "is_relative",
                0,
            )
            | (Self::Path | Self::PathBuf, "starts_with" | "ends_with", 1) => Output::Stop,
            (
                Self::Display
                | Self::Integer
                | Self::Float
                | Self::Text
                | Self::String
                | Self::Character,
                "to_string",
                0,
            )
            | (Self::Text, "to_owned", 0) => Output::Known(Self::String),
            (Self::String, "as_str", 0) => Output::Shared(Self::Text),
            (Self::String | Self::Text, "as_bytes", 0) => Output::Shared(Self::Slice),
            (Self::String | Self::Text, "chars", 0) => {
                Output::Nested(Self::Iterator, Self::Character, false)
            }
            (Self::String | Self::Text, "bytes", 0) => {
                Output::Nested(Self::Iterator, Self::Integer, false)
            }
            (
                Self::String | Self::Text,
                "lines" | "split_whitespace" | "split_ascii_whitespace",
                0,
            )
            | (Self::String | Self::Text, "split", 1) => {
                Output::Nested(Self::Iterator, Self::Text, true)
            }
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
    Nested(Standard, Standard, bool),
    Shared(Standard),
    Mutable(Standard),
    MutablePayload,
    Carry(Standard),
    Items,
    First,
    Payload,
    Preserve,
    Guard,
}
