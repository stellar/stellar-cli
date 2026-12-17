#![allow(clippy::missing_errors_doc, clippy::must_use_candidate)]
use std::fmt::Write;
use std::str::FromStr;

use itertools::Itertools;
use serde_json::{json, Value};
use stellar_xdr::{
    AccountId, BytesM, ContractExecutable, ContractExecutableExternalRef, ContractId,
    Error as XdrError, Hash, Int128Parts, Int256Parts, MuxedContract, MuxedEd25519Account,
    PublicKey, ScAddress, ScBytes, ScContractInstance, ScMap, ScMapEntry, ScNonceKey, ScSpecEntry,
    ScSpecEventV0, ScSpecFunctionV0, ScSpecTypeDef as ScType, ScSpecTypeMap, ScSpecTypeOption,
    ScSpecTypeResult, ScSpecTypeTuple, ScSpecTypeUdt, ScSpecTypeVec, ScSpecUdtEnumV0,
    ScSpecUdtErrorEnumCaseV0, ScSpecUdtErrorEnumV0, ScSpecUdtStructV0, ScSpecUdtUnionCaseTupleV0,
    ScSpecUdtUnionCaseV0, ScSpecUdtUnionCaseVoidV0, ScSpecUdtUnionV0, ScString, ScSymbol, ScVal,
    ScValType, ScVec, StringM, UInt128Parts, UInt256Parts, Uint256, VecM,
};

pub mod contract;
pub mod event;
pub mod terminal_json;
pub mod test_utils;
pub mod utils;
mod verify;
pub mod wasm;

pub use contract::sanitize;
pub use verify::SpecWarning;

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("an unknown error occurred")]
    Unknown,
    #[error("Invalid pair {0:#?} {1:#?}")]
    InvalidPair(ScVal, ScType),
    #[error("value is not parseable to {0:#?}")]
    InvalidValue(Option<ScType>),
    #[error("value {value} is not valid for user-defined type {name}")]
    InvalidUdtValue { name: String, value: String },
    #[error("Unknown case {0} for {1}")]
    EnumCase(String, String),
    #[error("Enum {0} missing value for type {1}")]
    EnumMissingSecondValue(String, String),
    #[error("Enum {0} is illformed")]
    IllFormedEnum(String),
    #[error("Unknown const case {0}")]
    EnumConst(u32),
    #[error("Enum const value must be a u32 or smaller")]
    EnumConstTooLarge(u64),
    #[error("Missing Entry {0}")]
    MissingEntry(String),
    #[error("Missing Spec")]
    MissingSpec,
    #[error(transparent)]
    Xdr(XdrError),
    #[error(transparent)]
    Serde(#[from] serde_json::Error),
    #[error(transparent)]
    Ethnum(#[from] core::num::ParseIntError),

    #[error("Missing key {0} in map")]
    MissingKey(String),
    #[error("Failed to convert {0} to number")]
    FailedNumConversion(serde_json::Number),
    #[error("First argument in an enum must be a sybmol")]
    EnumFirstValueNotSymbol,
    #[error("Failed to find enum case {0}")]
    FailedToFindEnumCase(String),
    #[error(transparent)]
    FailedSilceToByte(#[from] std::array::TryFromSliceError),
    #[error(transparent)]
    Infallible(#[from] std::convert::Infallible),
    #[error("Missing Error case {0}")]
    MissingErrorCase(u32),
    #[error(transparent)]
    Spec(#[from] soroban_spec::read::FromWasmError),
    #[error(transparent)]
    Base64Spec(#[from] soroban_spec::read::ParseSpecBase64Error),
}

#[derive(Default, Clone)]
pub struct Spec(pub Option<Vec<ScSpecEntry>>);

impl TryInto<Spec> for &[u8] {
    type Error = soroban_spec::read::FromWasmError;

    fn try_into(self) -> Result<Spec, Self::Error> {
        let spec = soroban_spec::read::from_wasm(self)?;
        Ok(Spec::new(spec.as_slice()))
    }
}

impl Spec {
    pub fn new(entries: &[ScSpecEntry]) -> Self {
        Self(Some(entries.to_vec()))
    }

    pub fn from_wasm(wasm: &[u8]) -> Result<Spec, Error> {
        let spec = soroban_spec::read::from_wasm(wasm)?;
        Ok(Spec::new(spec.as_slice()))
    }

    pub fn parse_base64(base64: &str) -> Result<Spec, Error> {
        let spec = soroban_spec::read::parse_base64(base64.as_bytes())?;
        Ok(Spec::new(spec.as_slice()))
    }
}

impl Spec {
    /// # Errors
    /// Could fail to find User Defined Type
    pub fn doc(&self, name: &str, type_: &ScType) -> Result<Option<&'static str>, Error> {
        let mut str = match type_ {
            ScType::Val
            | ScType::U64
            | ScType::I64
            | ScType::U128
            | ScType::I128
            | ScType::U32
            | ScType::I32
            | ScType::Result(_)
            | ScType::Vec(_)
            | ScType::Map(_)
            | ScType::Tuple(_)
            | ScType::BytesN(_)
            | ScType::Symbol
            | ScType::Error
            | ScType::Bytes
            | ScType::Void
            | ScType::Timepoint
            | ScType::Duration
            | ScType::U256
            | ScType::I256
            | ScType::String
            | ScType::Bool => String::new(),
            ScType::MuxedAddress => {
                String::from("Can be public key (G13..), contract ID (C13...), a muxed account (M13..), a muxed contract (W13..), or an identity")
            }
            ScType::Address => String::from(
                "Can be public key (G13..), a contract ID (C13...) or an identity (alice), ",
            ),
            ScType::Option(type_) => return self.doc(name, &type_.value_type),
            ScType::Udt(ScSpecTypeUdt { name }) => {
                let spec_type = self.find(&name.to_utf8_string_lossy())?;
                let spec_type_match = match spec_type {
                    ScSpecEntry::FunctionV0(ScSpecFunctionV0 { doc, .. })
                    | ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 { doc, .. })
                    | ScSpecEntry::UdtUnionV0(ScSpecUdtUnionV0 { doc, .. })
                    | ScSpecEntry::UdtEnumV0(ScSpecUdtEnumV0 { doc, .. })
                    | ScSpecEntry::UdtErrorEnumV0(ScSpecUdtErrorEnumV0 { doc, .. })
                    | ScSpecEntry::EventV0(ScSpecEventV0 { doc, .. }) => doc,
                };
                spec_type_match.to_utf8_string_lossy()
            }
        };

        if let Some(mut ex) = self.example(0, type_) {
            if ex.contains(' ') {
                ex = format!("'{ex}'");
            } else if ex.contains('"') {
                ex = ex.replace('"', "");
            }
            if matches!(type_, ScType::Bool) {
                ex = String::new();
            }
            let sep = if str.is_empty() { "" } else { "\n" };
            str = format!("{str}{sep}Example:\n  --{name} {ex}");
            if ex.contains('"') {}
        }
        if str.is_empty() {
            Ok(None)
        } else {
            Ok(Some(Box::leak(str.into_boxed_str())))
        }
    }

    /// # Errors
    ///
    /// Might return errors
    pub fn find(&self, name: &str) -> Result<&ScSpecEntry, Error> {
        self.0
            .as_ref()
            .and_then(|specs| {
                specs.iter().find(|e| {
                    let entry_name = match e {
                        ScSpecEntry::FunctionV0(x) => x.name.to_utf8_string_lossy(),
                        ScSpecEntry::UdtStructV0(x) => x.name.to_utf8_string_lossy(),
                        ScSpecEntry::UdtUnionV0(x) => x.name.to_utf8_string_lossy(),
                        ScSpecEntry::UdtEnumV0(x) => x.name.to_utf8_string_lossy(),
                        ScSpecEntry::UdtErrorEnumV0(x) => x.name.to_utf8_string_lossy(),
                        ScSpecEntry::EventV0(x) => x.name.to_utf8_string_lossy(),
                    };
                    name == entry_name
                })
            })
            .ok_or_else(|| Error::MissingEntry(sanitize(name)))
    }

    /// # Errors
    ///
    /// Might return errors
    pub fn find_function(&self, name: &str) -> Result<&ScSpecFunctionV0, Error> {
        match self.find(name)? {
            ScSpecEntry::FunctionV0(f) => Ok(f),
            _ => Err(Error::MissingEntry(sanitize(name))),
        }
    }
    //
    /// # Errors
    ///
    pub fn find_functions(&self) -> Result<impl Iterator<Item = &ScSpecFunctionV0>, Error> {
        Ok(self
            .0
            .as_deref()
            .ok_or(Error::MissingSpec)?
            .iter()
            .filter_map(|e| match e {
                ScSpecEntry::FunctionV0(x) => Some(x),
                _ => None,
            }))
    }

    /// # Errors
    ///
    pub fn find_error_type(&self, value: u32) -> Result<&ScSpecUdtErrorEnumCaseV0, Error> {
        if let ScSpecEntry::UdtErrorEnumV0(ScSpecUdtErrorEnumV0 { cases, .. }) =
            self.find("Error")?
        {
            if let Some(case) = cases.iter().find(|case| value == case.value) {
                return Ok(case);
            }
        }
        Err(Error::MissingErrorCase(value))
    }

    /// Find all event specs in the contract spec
    ///
    /// # Errors
    ///
    /// Returns an error if the spec is missing
    pub fn find_events(&self) -> Result<impl Iterator<Item = &ScSpecEventV0>, Error> {
        Ok(self
            .0
            .as_deref()
            .ok_or(Error::MissingSpec)?
            .iter()
            .filter_map(|e| match e {
                ScSpecEntry::EventV0(x) => Some(x),
                _ => None,
            }))
    }

    /// # Errors
    ///
    /// Might return errors
    pub fn from_string_primitive(s: &str, t: &ScType) -> Result<ScVal, Error> {
        Self::default().from_string(s, t)
    }

    /// # Errors
    ///
    /// Might return errors
    #[allow(clippy::wrong_self_convention)]
    pub fn from_string(&self, s: &str, t: &ScType) -> Result<ScVal, Error> {
        if let ScType::Option(b) = t {
            if s == "null" {
                return Ok(ScVal::Void);
            }
            let ScSpecTypeOption { value_type } = b.as_ref().clone();
            let v = value_type.as_ref().clone();
            return self.from_string(s, &v);
        }
        // Parse as string and for special types assume Value::String
        serde_json::from_str(s)
            .map_or_else(
                |e| match t {
                    ScType::Symbol
                    | ScType::String
                    | ScType::Bytes
                    | ScType::BytesN(_)
                    | ScType::U256
                    | ScType::I256
                    | ScType::U128
                    | ScType::I128
                    | ScType::Address
                    | ScType::MuxedAddress => Ok(Value::String(s.to_owned())),
                    ScType::Udt(ScSpecTypeUdt { name })
                        if matches!(
                            self.find(&name.to_utf8_string_lossy())?,
                            ScSpecEntry::UdtUnionV0(_) | ScSpecEntry::UdtStructV0(_)
                        ) =>
                    {
                        Ok(Value::String(s.to_owned()))
                    }
                    _ => Err(Error::Serde(e)),
                },
                |val| match t {
                    ScType::U128 | ScType::I128 | ScType::U256 | ScType::I256 => {
                        Ok(Value::String(s.to_owned()))
                    }
                    ScType::Bytes | ScType::BytesN(_) if matches!(val, Value::Number(_)) => {
                        Ok(Value::String(s.to_owned()))
                    }
                    ScType::String if !matches!(val, Value::String(_)) => {
                        Ok(Value::String(s.to_owned()))
                    }
                    ScType::Timepoint | ScType::Duration => {
                        // timepoint and duration both expect a JSON object with the value
                        // being the u64 number as a string, and key being the type name
                        let key = match t {
                            ScType::Timepoint => "timepoint",
                            ScType::Duration => "duration",
                            _ => unreachable!(),
                        };

                        Ok(json!({ key: s }))
                    }
                    _ => Ok(val),
                },
            )
            .and_then(|raw| self.from_json(&raw, t))
    }

    /// # Errors
    ///
    /// Might return errors
    #[allow(clippy::wrong_self_convention)]
    pub fn from_json(&self, v: &Value, t: &ScType) -> Result<ScVal, Error> {
        let val: ScVal = match (t, v) {
            (
                ScType::Bool
                | ScType::U128
                | ScType::I128
                | ScType::U256
                | ScType::I256
                | ScType::I32
                | ScType::I64
                | ScType::U32
                | ScType::U64
                | ScType::String
                | ScType::Symbol
                | ScType::Address
                | ScType::MuxedAddress
                | ScType::Bytes
                | ScType::BytesN(_),
                _,
            ) => from_json_primitives(v, t)?,

            // Vec parsing
            (ScType::Vec(elem), Value::Array(raw)) => {
                let converted: ScVec = raw
                    .iter()
                    .map(|item| self.from_json(item, &elem.element_type))
                    .collect::<Result<Vec<ScVal>, Error>>()?
                    .try_into()
                    .map_err(Error::Xdr)?;
                ScVal::Vec(Some(converted))
            }

            // Map parsing
            (ScType::Map(map), Value::Object(raw)) => self.parse_map(map, raw)?,

            // Option parsing
            (ScType::Option(_), Value::Null) => ScVal::Void,
            (ScType::Option(elem), v) => self.from_json(v, &elem.value_type)?,

            // Tuple parsing
            (ScType::Tuple(elem), Value::Array(raw)) => self.parse_tuple(t, elem, raw)?,

            // User defined types parsing
            (ScType::Udt(ScSpecTypeUdt { name }), _) => self.parse_udt(name, v)?,

            // TODO: Implement the rest of these
            (_, raw) => raw_value_for_type(raw, t)?,
        };
        Ok(val)
    }

    fn parse_udt(&self, name: &StringM<1024>, value: &Value) -> Result<ScVal, Error> {
        let name = &name.to_utf8_string_lossy();
        match (self.find(name)?, value) {
            (ScSpecEntry::UdtStructV0(strukt), Value::Object(map)) => {
                if strukt
                    .fields
                    .iter()
                    .any(|f| f.name.to_utf8_string_lossy() == "0")
                {
                    // Tuple struct: fields are positional ("0", "1", …). Look each
                    // one up by index and error on a missing key rather than
                    // unwrapping — a JSON object with the wrong field names (or too
                    // few entries) must be a clean error, not a panic.
                    let values = (0..strukt.fields.len())
                        .map(|i| {
                            let key = i.to_string();
                            map.get(&key)
                                .cloned()
                                .ok_or_else(|| Error::MissingKey(sanitize(&key)))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    self.parse_tuple_strukt(strukt, &values)
                } else {
                    self.parse_strukt(strukt, map)
                }
            }
            (ScSpecEntry::UdtStructV0(strukt), Value::Array(arr)) => {
                self.parse_tuple_strukt(strukt, arr)
            }
            (
                ScSpecEntry::UdtUnionV0(union),
                val @ (Value::Array(_) | Value::String(_) | Value::Object(_)),
            ) => self.parse_union(union, val),
            (ScSpecEntry::UdtEnumV0(enum_), Value::Number(num)) => parse_const_enum(num, enum_),
            // Any other UDT/value shape (e.g. a const enum given a string, or a
            // struct given a scalar) is a malformed argument — surface a clear
            // error instead of panicking. The value is user-supplied, so sanitize
            // it before embedding it in the message.
            (_, v) => Err(Error::InvalidUdtValue {
                name: sanitize(name),
                value: sanitize(&v.to_string()),
            }),
        }
    }

    fn parse_tuple_strukt(
        &self,
        strukt: &ScSpecUdtStructV0,
        array: &[Value],
    ) -> Result<ScVal, Error> {
        let items = strukt
            .fields
            .to_vec()
            .iter()
            .zip(array.iter())
            .map(|(f, v)| {
                let val = self.from_json(v, &f.type_)?;
                Ok(val)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(ScVal::Vec(Some(items.try_into().map_err(Error::Xdr)?)))
    }

    fn parse_strukt(
        &self,
        strukt: &ScSpecUdtStructV0,
        map: &serde_json::Map<String, Value>,
    ) -> Result<ScVal, Error> {
        let items = strukt
            .fields
            .to_vec()
            .iter()
            .map(|f| {
                let name = &f.name.to_utf8_string_lossy();
                let v = map
                    .get(name)
                    .ok_or_else(|| Error::MissingKey(sanitize(name)))?;
                let val = self.from_json(v, &f.type_)?;
                let key = StringM::from_str(name).unwrap();
                Ok(ScMapEntry {
                    key: ScVal::Symbol(key.into()),
                    val,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let map = ScMap::sorted_from(items).map_err(Error::Xdr)?;
        Ok(ScVal::Map(Some(map)))
    }

    fn parse_union(&self, union: &ScSpecUdtUnionV0, value: &Value) -> Result<ScVal, Error> {
        let (enum_case, rest) = match value {
            Value::String(s) => (s, None),
            Value::Object(o) if o.len() == 1 => {
                let res = match o.values().next().unwrap() {
                    // A tuple-case payload given as a positional object ("0", "1",
                    // …): look each index up and error on a missing key rather
                    // than unwrapping, so a non-contiguous or short object is a
                    // clean error instead of a panic.
                    Value::Object(obj) if obj.contains_key("0") => {
                        let arr = (0..obj.len())
                            .map(|i| {
                                let key = i.to_string();
                                obj.get(&key)
                                    .cloned()
                                    .ok_or_else(|| Error::MissingKey(sanitize(&key)))
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        Some(Value::Array(arr))
                    }
                    v => Some(v.clone()),
                };
                (o.keys().next().unwrap(), res)
            }
            // A union must be given its case name as a string or a single-key
            // object naming one case; anything else (empty object, multiple keys,
            // an array, …) is malformed — error instead of panicking.
            _ => {
                return Err(Error::IllFormedEnum(sanitize(
                    &union.name.to_utf8_string_lossy(),
                )))
            }
        };
        let case = union
            .cases
            .iter()
            .find(|c| {
                let name = match c {
                    ScSpecUdtUnionCaseV0::VoidV0(v) => &v.name,
                    ScSpecUdtUnionCaseV0::TupleV0(v) => &v.name,
                };
                enum_case == &name.to_utf8_string_lossy()
            })
            .ok_or_else(|| {
                Error::EnumCase(
                    sanitize(enum_case),
                    sanitize(&union.name.to_utf8_string_lossy()),
                )
            })?;

        let mut res = vec![ScVal::Symbol(ScSymbol(
            enum_case.try_into().map_err(Error::Xdr)?,
        ))];

        match (case, rest) {
            (ScSpecUdtUnionCaseV0::VoidV0(_), _) | (ScSpecUdtUnionCaseV0::TupleV0(_), None) => (),
            (ScSpecUdtUnionCaseV0::TupleV0(ScSpecUdtUnionCaseTupleV0 { type_, .. }), Some(arr))
                if type_.len() == 1 =>
            {
                res.push(self.from_json(&arr, &type_[0])?);
            }
            (
                ScSpecUdtUnionCaseV0::TupleV0(ScSpecUdtUnionCaseTupleV0 { type_, .. }),
                Some(Value::Array(arr)),
            ) if arr.len() == type_.len() => {
                res.extend(
                    arr.iter()
                        .zip(type_.iter())
                        .map(|(elem, ty)| self.from_json(elem, ty))
                        .collect::<Result<Vec<_>, _>>()?,
                );
            }
            // A multi-field tuple case needs exactly one value per field. Anything
            // else — an array of the wrong length, or a non-array payload — would
            // otherwise be silently truncated by the `zip` above into an
            // incomplete ScVal, so reject it as malformed instead.
            (ScSpecUdtUnionCaseV0::TupleV0(ScSpecUdtUnionCaseTupleV0 { .. }), Some(_)) => {
                return Err(Error::IllFormedEnum(sanitize(
                    &union.name.to_utf8_string_lossy(),
                )))
            }
        }
        Ok(ScVal::Vec(Some(res.try_into().map_err(Error::Xdr)?)))
    }

    fn parse_tuple(
        &self,
        t: &ScType,
        tuple: &ScSpecTypeTuple,
        items: &[Value],
    ) -> Result<ScVal, Error> {
        let ScSpecTypeTuple { value_types } = tuple;
        if items.len() != value_types.len() {
            return Err(Error::InvalidValue(Some(t.clone())));
        }
        let parsed: Result<Vec<ScVal>, Error> = items
            .iter()
            .zip(value_types.iter())
            .map(|(item, t)| self.from_json(item, t))
            .collect();
        let converted: ScVec = parsed?.try_into().map_err(Error::Xdr)?;
        Ok(ScVal::Vec(Some(converted)))
    }

    fn parse_map(
        &self,
        map: &ScSpecTypeMap,
        value_map: &serde_json::Map<String, Value>,
    ) -> Result<ScVal, Error> {
        let ScSpecTypeMap {
            key_type,
            value_type,
        } = map;
        // TODO: What do we do if the expected key_type is not a string or symbol?
        let parsed: Result<Vec<ScMapEntry>, Error> = value_map
            .iter()
            .map(|(k, v)| -> Result<ScMapEntry, Error> {
                let key = self.from_string(k, key_type)?;
                let val = self.from_json(v, value_type)?;
                Ok(ScMapEntry { key, val })
            })
            .collect();
        Ok(ScVal::Map(Some(
            ScMap::sorted_from(parsed?).map_err(Error::Xdr)?,
        )))
    }
}

impl Spec {
    /// # Errors
    ///
    /// Might return `Error::InvalidValue`
    ///
    /// # Panics
    ///
    /// May panic
    pub fn xdr_to_json(&self, val: &ScVal, output: &ScType) -> Result<Value, Error> {
        Ok(match (val, output) {
            (ScVal::Void, ScType::Val | ScType::Option(_) | ScType::Tuple(_))
            | (ScVal::Map(None) | ScVal::Vec(None), ScType::Option(_)) => Value::Null,
            (ScVal::Bool(_), ScType::Bool)
            | (ScVal::Void, ScType::Void)
            | (ScVal::String(_), ScType::String)
            | (ScVal::Symbol(_), ScType::Symbol)
            | (ScVal::U64(_), ScType::U64)
            | (ScVal::I64(_), ScType::I64)
            | (ScVal::U32(_), ScType::U32)
            | (ScVal::I32(_), ScType::I32)
            | (ScVal::U128(_), ScType::U128)
            | (ScVal::I128(_), ScType::I128)
            | (ScVal::U256(_), ScType::U256)
            | (ScVal::I256(_), ScType::I256)
            | (ScVal::Duration(_), ScType::Duration)
            | (ScVal::Timepoint(_), ScType::Timepoint)
            | (
                ScVal::ContractInstance(_)
                | ScVal::LedgerKeyContractInstance
                | ScVal::LedgerKeyNonce(_),
                _,
            )
            | (ScVal::Address(_), ScType::Address | ScType::MuxedAddress)
            | (ScVal::Bytes(_), ScType::Bytes | ScType::BytesN(_))
            | (ScVal::Error(_), ScType::Error) => to_json(val)?,

            (val, ScType::Result(inner)) => self.xdr_to_json(val, &inner.ok_type)?,

            (val, ScType::Option(inner)) => self.xdr_to_json(val, &inner.value_type)?,

            // ScType::Val is the generic Soroban value type that can hold any ScVal.
            // Delegate to to_json which handles all ScVal variants without type info.
            (val, ScType::Val) => to_json(val)?,

            (ScVal::Map(Some(_)) | ScVal::Vec(Some(_)) | ScVal::U32(_), type_) => {
                self.sc_object_to_json(val, type_)?
            }

            (v, typed) => return Err(Error::InvalidPair(v.clone(), typed.clone())),
        })
    }

    /// # Errors
    ///
    /// Might return an error
    pub fn vec_m_to_json<const MAX: u32>(
        &self,
        vec_m: &VecM<ScVal, MAX>,
        type_: &ScType,
    ) -> Result<Value, Error> {
        Ok(Value::Array(
            vec_m
                .to_vec()
                .iter()
                .map(|sc_val| self.xdr_to_json(sc_val, type_))
                .collect::<Result<Vec<_>, Error>>()?,
        ))
    }

    /// # Errors
    ///
    /// Might return an error
    pub fn sc_map_to_json(&self, sc_map: &ScMap, type_: &ScSpecTypeMap) -> Result<Value, Error> {
        let v = sc_map
            .iter()
            .map(|ScMapEntry { key, val }| {
                // Extract the raw string value rather than JSON-serializing it, otherwise
                // string/symbol keys get double-encoded (e.g. `"\"bar\""` instead of `"bar"`).
                let key_s = match self.xdr_to_json(key, &type_.key_type)? {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                let val_value = self.xdr_to_json(val, &type_.value_type)?;
                Ok((key_s, val_value))
            })
            .collect::<Result<serde_json::Map<String, Value>, Error>>()?;
        Ok(Value::Object(v))
    }

    /// # Errors
    ///
    /// Might return an error
    ///
    /// # Panics
    ///
    /// May panic
    pub fn udt_to_json(&self, name: &StringM<1024>, sc_obj: &ScVal) -> Result<Value, Error> {
        let name = &name.to_utf8_string_lossy();
        let udt = self.find(name)?;
        Ok(match (sc_obj, udt) {
            (ScVal::Map(Some(map)), ScSpecEntry::UdtStructV0(strukt)) => serde_json::Value::Object(
                strukt
                    .fields
                    .iter()
                    .zip(map.iter())
                    .map(|(field, entry)| {
                        let val = self.xdr_to_json(&entry.val, &field.type_)?;
                        Ok((field.name.to_utf8_string_lossy(), val))
                    })
                    .collect::<Result<serde_json::Map<String, _>, Error>>()?,
            ),
            (ScVal::Vec(Some(vec_)), ScSpecEntry::UdtStructV0(strukt)) => Value::Array(
                strukt
                    .fields
                    .iter()
                    .zip(vec_.iter())
                    .map(|(field, entry)| self.xdr_to_json(entry, &field.type_))
                    .collect::<Result<Vec<_>, Error>>()?,
            ),
            (ScVal::Vec(Some(vec_)), ScSpecEntry::UdtUnionV0(union)) => {
                let v = vec_.to_vec();
                let (first, rest) = match v.split_at(1) {
                    ([first], []) => (first, None),
                    ([first], rest) => (first, Some(rest)),
                    _ => {
                        return Err(Error::IllFormedEnum(sanitize(
                            &union.name.to_utf8_string_lossy(),
                        )))
                    }
                };

                let ScVal::Symbol(case_name) = first else {
                    return Err(Error::EnumFirstValueNotSymbol);
                };
                let case = union
                    .cases
                    .iter()
                    .find(|case| {
                        let name = match case {
                            ScSpecUdtUnionCaseV0::VoidV0(v) => &v.name,
                            ScSpecUdtUnionCaseV0::TupleV0(v) => &v.name,
                        };
                        name.as_vec() == case_name.as_vec()
                    })
                    .ok_or_else(|| {
                        Error::FailedToFindEnumCase(sanitize(&case_name.to_utf8_string_lossy()))
                    })?;

                let case_name = case_name.to_utf8_string_lossy();
                match case {
                    ScSpecUdtUnionCaseV0::TupleV0(v) => {
                        let rest = rest.ok_or_else(|| {
                            Error::EnumMissingSecondValue(
                                sanitize(&union.name.to_utf8_string_lossy()),
                                sanitize(&case_name),
                            )
                        })?;
                        let val = if v.type_.len() == 1 {
                            self.xdr_to_json(&rest[0], &v.type_[0])?
                        } else {
                            Value::Array(
                                v.type_
                                    .iter()
                                    .zip(rest.iter())
                                    .map(|(type_, val)| self.xdr_to_json(val, type_))
                                    .collect::<Result<Vec<_>, Error>>()?,
                            )
                        };

                        Value::Object([(case_name, val)].into_iter().collect())
                    }
                    ScSpecUdtUnionCaseV0::VoidV0(_) => Value::String(case_name),
                }
            }
            (ScVal::U32(v), ScSpecEntry::UdtEnumV0(_enum_)) => {
                Value::Number(serde_json::Number::from(*v))
            }
            (s, _) => {
                return Err(Error::InvalidUdtValue {
                    name: sanitize(name),
                    value: sanitize(&format!("{s:?}")),
                })
            }
        })
    }

    /// # Errors
    ///
    /// Might return an error
    ///
    /// # Panics
    ///
    /// Some types are not yet supported and will cause a panic if supplied
    pub fn sc_object_to_json(&self, val: &ScVal, spec_type: &ScType) -> Result<Value, Error> {
        Ok(match (val, spec_type) {
            (ScVal::Vec(Some(ScVec(vec_m))), ScType::Vec(type_)) => {
                self.vec_m_to_json(vec_m, &type_.element_type)?
            }
            (ScVal::Vec(Some(ScVec(vec_m))), ScType::Tuple(tuple_type)) => Value::Array(
                vec_m
                    .iter()
                    .zip(tuple_type.value_types.iter())
                    .map(|(v, t)| self.xdr_to_json(v, t))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            (
                sc_obj @ (ScVal::Vec(_) | ScVal::Map(_) | ScVal::U32(_)),
                ScType::Udt(ScSpecTypeUdt { name }),
            ) => self.udt_to_json(name, sc_obj)?,

            (ScVal::Map(Some(map)), ScType::Map(map_type)) => self.sc_map_to_json(map, map_type)?,

            (ScVal::U64(u64_), ScType::U64) => Value::Number(serde_json::Number::from(*u64_)),

            (ScVal::I64(i64_), ScType::I64) => Value::Number(serde_json::Number::from(*i64_)),
            (int @ ScVal::U128(_), ScType::U128) => {
                // Always output u128s as strings
                let v: u128 = int
                    .clone()
                    .try_into()
                    .map_err(|()| Error::InvalidValue(Some(ScType::U128)))?;
                Value::String(v.to_string())
            }

            (int @ ScVal::I128(_), ScType::I128) => {
                // Always output u128s as strings
                let v: i128 = int
                    .clone()
                    .try_into()
                    .map_err(|()| Error::InvalidValue(Some(ScType::I128)))?;
                Value::String(v.to_string())
            }

            (ScVal::Bytes(v), ScType::Bytes | ScType::BytesN(_)) => {
                Value::String(to_lower_hex(v.as_slice()))
            }

            (ScVal::ContractInstance(_), _) => to_json(val)?,

            (ScVal::Address(v), ScType::Address | ScType::MuxedAddress) => sc_address_to_json(v),

            (ok_val, ScType::Result(result_type)) => {
                let ScSpecTypeResult { ok_type, .. } = result_type.as_ref();
                self.xdr_to_json(ok_val, ok_type)?
            }

            (x, y) => return Err(Error::InvalidPair(x.clone(), y.clone())),
        })
    }
}

/// # Errors
///
/// Might return an error
pub fn from_string_primitive(s: &str, t: &ScType) -> Result<ScVal, Error> {
    Spec::from_string_primitive(s, t)
}

fn parse_const_enum(num: &serde_json::Number, enum_: &ScSpecUdtEnumV0) -> Result<ScVal, Error> {
    let num = num
        .as_u64()
        .ok_or_else(|| Error::FailedNumConversion(num.clone()))?;
    let num = u32::try_from(num).map_err(|_| Error::EnumConstTooLarge(num))?;
    enum_
        .cases
        .iter()
        .find(|c| c.value == num)
        .ok_or(Error::EnumConst(num))
        .map(|c| ScVal::U32(c.value))
}

/// # Errors
///
/// Might return an error
#[allow(clippy::too_many_lines)]
pub fn from_json_primitives(v: &Value, t: &ScType) -> Result<ScVal, Error> {
    let val: ScVal = match (t, v) {
        // Boolean parsing
        (ScType::Bool, Value::Bool(true)) => ScVal::Bool(true),
        (ScType::Bool, Value::Bool(false)) => ScVal::Bool(false),

        // Number parsing
        (ScType::U128, Value::String(s)) => {
            let val: u128 = u128::from_str(s).map_err(|_| Error::InvalidValue(Some(t.clone())))?;
            let bytes = val.to_be_bytes();
            let (hi, lo) = bytes.split_at(8);
            ScVal::U128(UInt128Parts {
                hi: u64::from_be_bytes(hi.try_into()?),
                lo: u64::from_be_bytes(lo.try_into()?),
            })
        }

        (ScType::I128, Value::String(s)) => {
            let val: i128 = i128::from_str(s).map_err(|_| Error::InvalidValue(Some(t.clone())))?;
            let bytes = val.to_be_bytes();
            let (hi, lo) = bytes.split_at(8);
            ScVal::I128(Int128Parts {
                hi: i64::from_be_bytes(hi.try_into()?),
                lo: u64::from_be_bytes(lo.try_into()?),
            })
        }

        // Number parsing
        (ScType::U256, Value::String(s)) => {
            let (hi, lo) = ethnum::U256::from_str_prefixed(s)?.into_words();
            let hi_bytes = hi.to_be_bytes();
            let (hi_hi, hi_lo) = hi_bytes.split_at(8);
            let lo_bytes = lo.to_be_bytes();
            let (lo_hi, lo_lo) = lo_bytes.split_at(8);
            ScVal::U256(UInt256Parts {
                hi_hi: u64::from_be_bytes(hi_hi.try_into()?),
                hi_lo: u64::from_be_bytes(hi_lo.try_into()?),
                lo_hi: u64::from_be_bytes(lo_hi.try_into()?),
                lo_lo: u64::from_be_bytes(lo_lo.try_into()?),
            })
        }
        (ScType::I256, Value::String(s)) => {
            let (hi, lo) = ethnum::I256::from_str_prefixed(s)?.into_words();
            let hi_bytes = hi.to_be_bytes();
            let (hi_hi, hi_lo) = hi_bytes.split_at(8);
            let lo_bytes = lo.to_be_bytes();
            let (lo_hi, lo_lo) = lo_bytes.split_at(8);
            ScVal::I256(Int256Parts {
                hi_hi: i64::from_be_bytes(hi_hi.try_into()?),
                hi_lo: u64::from_be_bytes(hi_lo.try_into()?),
                lo_hi: u64::from_be_bytes(lo_hi.try_into()?),
                lo_lo: u64::from_be_bytes(lo_lo.try_into()?),
            })
        }

        (ScType::I32, Value::Number(n)) => ScVal::I32(
            n.as_i64()
                .ok_or_else(|| Error::InvalidValue(Some(t.clone())))?
                .try_into()
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?,
        ),
        (ScType::U32, Value::Number(n)) => ScVal::U32(
            n.as_u64()
                .ok_or_else(|| Error::InvalidValue(Some(t.clone())))?
                .try_into()
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?,
        ),
        (ScType::I64, Value::Number(n)) => ScVal::I64(
            n.as_i64()
                .ok_or_else(|| Error::InvalidValue(Some(t.clone())))?,
        ),
        (ScType::U64 | ScType::Timepoint | ScType::Duration, Value::Number(n)) => ScVal::U64(
            n.as_u64()
                .ok_or_else(|| Error::InvalidValue(Some(t.clone())))?,
        ),

        // Symbol parsing
        (ScType::Symbol, Value::String(s)) => ScVal::Symbol(ScSymbol(
            s.as_bytes()
                .try_into()
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?,
        )),

        (ScType::Address | ScType::MuxedAddress, Value::String(s)) => sc_address_from_json(s)?,

        // Bytes parsing
        (ScType::BytesN(bytes), Value::String(s)) => ScVal::Bytes(ScBytes({
            if bytes.n == 32 {
                // Bytes might be a strkey, try parsing it as one. Contract devs should use the new
                // proper Address type, but for backwards compatibility some contracts might use a
                // BytesN<32> to represent an Address.
                if let Ok(key) = sc_address_from_json(s) {
                    return Ok(key);
                }
            }
            // Bytes are not an address, just parse as a hex string
            utils::padded_hex_from_str(s, bytes.n as usize)
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?
                .try_into()
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?
        })),
        (ScType::BytesN(_) | ScType::Bytes, Value::Number(_)) => {
            return Err(Error::InvalidValue(Some(t.clone())));
        }
        (ScType::Bytes, Value::String(s)) => ScVal::Bytes(
            hex::decode(s)
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?
                .try_into()
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?,
        ),
        (ScType::Bytes | ScType::BytesN(_), Value::Array(raw)) => {
            let b: Result<Vec<u8>, Error> = raw
                .iter()
                .map(|item| {
                    item.as_u64()
                        .ok_or_else(|| Error::InvalidValue(Some(t.clone())))?
                        .try_into()
                        .map_err(|_| Error::InvalidValue(Some(t.clone())))
                })
                .collect();
            let converted: BytesM<{ u32::MAX }> = b?.try_into().map_err(Error::Xdr)?;
            ScVal::Bytes(ScBytes(converted))
        }

        (ScType::String, Value::String(s)) => ScVal::String(ScString(
            s.try_into()
                .map_err(|_| Error::InvalidValue(Some(t.clone())))?,
        )),
        // Todo make proper error Which shouldn't exist
        (_, raw) => raw_value_for_type(raw, t)?,
    };
    Ok(val)
}

/// Parses a raw ScVal in its JSON form, such as `{"u64":"5"}`, and checks that
/// it is the kind of value the spec expects. Without the check a value of any
/// type could be sent where, for example, a `u32` is declared, and the result
/// could then not be printed.
fn raw_value_for_type(raw: &Value, t: &ScType) -> Result<ScVal, Error> {
    let val: ScVal = serde_json::from_value(raw.clone())?;
    if raw_value_fits(&val, t) {
        Ok(val)
    } else {
        Err(Error::InvalidValue(Some(t.clone())))
    }
}

fn raw_value_fits(val: &ScVal, t: &ScType) -> bool {
    let expected = match t {
        // These accept any value, or are checked against the spec elsewhere.
        ScType::Val | ScType::Udt(_) | ScType::Result(_) => return true,
        ScType::Option(o) => {
            return matches!(val, ScVal::Void) || raw_value_fits(val, &o.value_type)
        }
        ScType::Vec(v) => {
            return match val {
                ScVal::Vec(items) => items
                    .iter()
                    .flat_map(|items| items.iter())
                    .all(|item| raw_value_fits(item, &v.element_type)),
                _ => false,
            }
        }
        ScType::Tuple(tuple) => {
            return match val {
                ScVal::Vec(items) => {
                    let items = items.as_ref().map_or(&[][..], |items| items.as_slice());
                    items.len() == tuple.value_types.len()
                        && items
                            .iter()
                            .zip(tuple.value_types.iter())
                            .all(|(item, t)| raw_value_fits(item, t))
                }
                _ => false,
            }
        }
        ScType::Map(m) => {
            return match val {
                ScVal::Map(entries) => entries.iter().flat_map(|e| e.iter()).all(|e| {
                    raw_value_fits(&e.key, &m.key_type) && raw_value_fits(&e.val, &m.value_type)
                }),
                _ => false,
            }
        }
        ScType::Bool => ScValType::Bool,
        ScType::Void => ScValType::Void,
        ScType::Error => ScValType::Error,
        ScType::U32 => ScValType::U32,
        ScType::I32 => ScValType::I32,
        ScType::U64 => ScValType::U64,
        ScType::I64 => ScValType::I64,
        ScType::Timepoint => ScValType::Timepoint,
        ScType::Duration => ScValType::Duration,
        ScType::U128 => ScValType::U128,
        ScType::I128 => ScValType::I128,
        ScType::U256 => ScValType::U256,
        ScType::I256 => ScValType::I256,
        ScType::Bytes | ScType::BytesN(_) => ScValType::Bytes,
        ScType::String => ScValType::String,
        ScType::Symbol => ScValType::Symbol,
        ScType::Address | ScType::MuxedAddress => ScValType::Address,
    };
    val.discriminant() == expected
}

/// # Errors
///
/// Might return an error
pub fn to_string(v: &ScVal) -> Result<String, Error> {
    #[allow(clippy::match_same_arms)]
    Ok(match v {
        // If symbols are a top-level thing we omit the wrapping quotes
        // TODO: Decide if this is a good idea or not.
        ScVal::Symbol(v) => std::str::from_utf8(v.as_slice())
            .map_err(|_| Error::InvalidValue(Some(ScType::Symbol)))?
            .to_string(),
        ScVal::LedgerKeyContractInstance => "LedgerKeyContractInstance".to_string(),
        #[allow(clippy::disallowed_methods)] // escaped by callers at print time
        _ => serde_json::to_string(&to_json(v)?)?,
    })
}

/// # Errors
///
/// Might return an error
#[allow(clippy::too_many_lines)]
pub fn to_json(v: &ScVal) -> Result<Value, Error> {
    #[allow(clippy::match_same_arms)]
    let val: Value = match v {
        ScVal::Bool(b) => Value::Bool(*b),
        ScVal::Void => Value::Null,
        ScVal::LedgerKeyContractInstance => Value::String("LedgerKeyContractInstance".to_string()),
        ScVal::U64(v) => Value::Number(serde_json::Number::from(*v)),
        ScVal::Timepoint(tp) => Value::Number(serde_json::Number::from(tp.0)),
        ScVal::Duration(d) => Value::Number(serde_json::Number::from(d.0)),
        ScVal::I64(v) => Value::Number(serde_json::Number::from(*v)),
        ScVal::U32(v) => Value::Number(serde_json::Number::from(*v)),
        ScVal::I32(v) => Value::Number(serde_json::Number::from(*v)),
        ScVal::Symbol(v) => Value::String(
            std::str::from_utf8(v.as_slice())
                .map_err(|_| Error::InvalidValue(Some(ScType::Symbol)))?
                .to_string(),
        ),
        ScVal::String(v) => Value::String(
            std::str::from_utf8(v.as_slice())
                .map_err(|_| Error::InvalidValue(Some(ScType::Symbol)))?
                .to_string(),
        ),
        ScVal::Vec(v) => {
            let values: Result<Vec<Value>, Error> = v.as_ref().map_or_else(
                || Ok(vec![]),
                |v| {
                    v.iter()
                        .map(|item| -> Result<Value, Error> { to_json(item) })
                        .collect()
                },
            );
            Value::Array(values?)
        }
        ScVal::Map(None) => Value::Object(serde_json::Map::with_capacity(0)),
        ScVal::Map(Some(v)) => {
            // TODO: What do we do if the key is not a string?
            let mut m = serde_json::Map::<String, Value>::with_capacity(v.len());
            for ScMapEntry { key, val } in v.iter() {
                let k: String = to_string(key)?;
                let v: Value = to_json(val).map_err(|_| Error::InvalidValue(None))?;
                m.insert(k, v);
            }
            Value::Object(m)
        }
        ScVal::Bytes(v) => Value::String(to_lower_hex(v.as_slice())),
        ScVal::Address(v) => sc_address_to_json(v),
        ScVal::U128(n) => {
            let hi: [u8; 8] = n.hi.to_be_bytes();
            let lo: [u8; 8] = n.lo.to_be_bytes();
            let bytes = [hi, lo].concat();
            // Always output u128s as strings
            let v = u128::from_be_bytes(
                bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| Error::InvalidValue(Some(ScType::I128)))?,
            )
            .to_string();
            Value::String(v)
        }
        ScVal::I128(n) => {
            let hi: [u8; 8] = n.hi.to_be_bytes();
            let lo: [u8; 8] = n.lo.to_be_bytes();
            let bytes = [hi, lo].concat();
            // Always output u128s as strings
            let v = i128::from_be_bytes(
                bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| Error::InvalidValue(Some(ScType::I128)))?,
            )
            .to_string();
            Value::String(v)
        }
        ScVal::U256(u256parts) => {
            let bytes = [
                u256parts.hi_hi.to_be_bytes(),
                u256parts.hi_lo.to_be_bytes(),
                u256parts.lo_hi.to_be_bytes(),
                u256parts.lo_lo.to_be_bytes(),
            ]
            .concat();
            let u256 = ethnum::U256::from_be_bytes(
                bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| Error::InvalidValue(Some(ScType::U256)))?,
            );
            Value::String(u256.to_string())
        }
        ScVal::I256(i256parts) => {
            let bytes = [
                i256parts.hi_hi.to_be_bytes(),
                i256parts.hi_lo.to_be_bytes(),
                i256parts.lo_hi.to_be_bytes(),
                i256parts.lo_lo.to_be_bytes(),
            ]
            .concat();
            let i256 = ethnum::I256::from_be_bytes(
                bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| Error::InvalidValue(Some(ScType::I256)))?,
            );
            Value::String(i256.to_string())
        }
        ScVal::ContractInstance(ScContractInstance {
            executable: ContractExecutable::Wasm(hash),
            ..
        }) => json!({ "hash": hash }),
        ScVal::ContractInstance(ScContractInstance {
            executable: ContractExecutable::StellarAsset,
            ..
        }) => json!({"SAC": true}),
        ScVal::ContractInstance(ScContractInstance {
            executable:
                ContractExecutable::ExternalRef(ContractExecutableExternalRef {
                    executable_owner,
                    tag,
                }),
            ..
        }) => json!({
            "executable_owner": sc_address_to_json(executable_owner),
            "tag": std::str::from_utf8(tag.as_slice())
                .map_err(|_| Error::InvalidValue(Some(ScType::String)))?
                .to_string(),
        }),
        ScVal::LedgerKeyNonce(ScNonceKey { nonce }) => {
            Value::Number(serde_json::Number::from(*nonce))
        }
        ScVal::ExecutableTag(v) => Value::String(
            std::str::from_utf8(v.as_slice())
                .map_err(|_| Error::InvalidValue(Some(ScType::String)))?
                .to_string(),
        ),
        ScVal::Error(e) => serde_json::to_value(e)?,
    };
    Ok(val)
}

fn sc_address_to_json(v: &ScAddress) -> Value {
    match v {
        ScAddress::Account(AccountId(PublicKey::PublicKeyTypeEd25519(Uint256(k)))) => {
            Value::String(format!("{}", stellar_strkey::ed25519::PublicKey(*k)))
        }
        ScAddress::Contract(ContractId(h)) => {
            Value::String(format!("{}", stellar_strkey::Contract(h.clone().into())))
        }
        ScAddress::MuxedAccount(MuxedEd25519Account { ed25519, id }) => Value::String(format!(
            "{}",
            stellar_strkey::ed25519::MuxedAccount {
                ed25519: ed25519.0,
                id: *id,
            }
        )),
        ScAddress::MuxedContract(MuxedContract {
            id,
            contract_id: ContractId(h),
        }) => Value::String(format!(
            "{}",
            stellar_strkey::MuxedContract {
                contract_id: h.0,
                id: *id,
            }
        )),
        ScAddress::ClaimableBalance(_) => todo!("ClaimableBalance is not supported"),
        ScAddress::LiquidityPool(_) => todo!("LiquidityPool is not supported"),
    }
}

fn sc_address_from_json(s: &str) -> Result<ScVal, Error> {
    stellar_strkey::Strkey::from_string(s)
        .map_err(|_| Error::InvalidValue(Some(ScType::Address)))
        .map(|parsed| match parsed {
            stellar_strkey::Strkey::PublicKeyEd25519(p) => Some(ScVal::Address(
                ScAddress::Account(AccountId(PublicKey::PublicKeyTypeEd25519(Uint256(p.0)))),
            )),
            stellar_strkey::Strkey::Contract(c) => {
                Some(ScVal::Address(ScAddress::Contract(ContractId(Hash(c.0)))))
            }
            stellar_strkey::Strkey::MuxedAccountEd25519(m) => Some(ScVal::Address(
                ScAddress::MuxedAccount(MuxedEd25519Account {
                    ed25519: Uint256(m.ed25519),
                    id: m.id,
                }),
            )),
            stellar_strkey::Strkey::MuxedContract(m) => {
                Some(ScVal::Address(ScAddress::MuxedContract(MuxedContract {
                    id: m.id,
                    contract_id: ContractId(Hash(m.contract_id)),
                })))
            }
            _ => None,
        })?
        .ok_or(Error::InvalidValue(Some(ScType::Address)))
}

fn to_lower_hex(bytes: &[u8]) -> String {
    let mut res = String::with_capacity(bytes.len());
    for b in bytes {
        let _ = write!(res, "{b:02x}");
    }
    res
}

impl Spec {
    #[must_use]
    pub fn arg_value_name(&self, type_: &ScType, depth: usize) -> Option<String> {
        match type_ {
            ScType::U64 => Some("u64".to_string()),
            ScType::I64 => Some("i64".to_string()),
            ScType::U128 => Some("u128".to_string()),
            ScType::I128 => Some("i128".to_string()),
            ScType::U32 => Some("u32".to_string()),
            ScType::I32 => Some("i32".to_string()),
            ScType::Bool => Some("bool".to_string()),
            ScType::Symbol => Some("Symbol".to_string()),
            ScType::Error => Some("Error".to_string()),
            ScType::Bytes => Some("hex_bytes".to_string()),
            ScType::Address => Some("Address".to_string()),
            ScType::Void => Some("Null".to_string()),
            ScType::Timepoint => Some("Timepoint".to_string()),
            ScType::Duration => Some("Duration".to_string()),
            ScType::U256 => Some("u256".to_string()),
            ScType::I256 => Some("i256".to_string()),
            ScType::String => Some("String".to_string()),
            ScType::MuxedAddress => Some("MuxedAddress".to_string()),
            ScType::Option(val) => {
                let ScSpecTypeOption { value_type } = val.as_ref();
                let inner = self.arg_value_name(value_type.as_ref(), depth + 1)?;
                Some(format!("Option<{inner}>"))
            }
            ScType::Vec(val) => {
                let ScSpecTypeVec { element_type } = val.as_ref();
                let inner = self.arg_value_name(element_type.as_ref(), depth + 1)?;
                Some(format!("Array<{inner}>"))
            }
            ScType::Result(val) => {
                let ScSpecTypeResult {
                    ok_type,
                    error_type,
                } = val.as_ref();
                let ok = self.arg_value_name(ok_type.as_ref(), depth + 1)?;
                let error = self.arg_value_name(error_type.as_ref(), depth + 1)?;
                Some(format!("Result<{ok}, {error}>"))
            }
            ScType::Tuple(val) => {
                let ScSpecTypeTuple { value_types } = val.as_ref();
                let names = value_types
                    .iter()
                    .map(|t| self.arg_value_name(t, depth + 1))
                    .collect::<Option<Vec<_>>>()?
                    .join(", ");
                Some(format!("Tuple<{names}>"))
            }
            ScType::Map(val) => {
                let ScSpecTypeMap {
                    key_type,
                    value_type,
                } = val.as_ref();
                let (key, val) = (
                    self.arg_value_name(key_type.as_ref(), depth + 1)?,
                    self.arg_value_name(value_type.as_ref(), depth + 1)?,
                );
                Some(format!("Map<{key}, {val}>"))
            }
            ScType::BytesN(t) => Some(format!("{}_hex_bytes", t.n)),
            ScType::Udt(ScSpecTypeUdt { name }) => {
                match self.find(&name.to_utf8_string_lossy()).ok()? {
                    ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 { fields, .. })
                        if fields
                            .first()
                            .is_some_and(|f| f.name.to_utf8_string_lossy() == "0") =>
                    {
                        let fields = fields
                            .iter()
                            .map(|t| self.arg_value_name(&t.type_, depth + 1))
                            .collect::<Option<Vec<_>>>()?
                            .join(", ");
                        Some(format!("[{fields}]"))
                    }
                    ScSpecEntry::UdtStructV0(strukt) => self.arg_value_udt(strukt, depth),
                    ScSpecEntry::UdtUnionV0(union) => self.arg_value_union(union, depth),
                    ScSpecEntry::UdtEnumV0(enum_) => Some(arg_value_enum(enum_)),
                    ScSpecEntry::FunctionV0(_)
                    | ScSpecEntry::UdtErrorEnumV0(_)
                    | ScSpecEntry::EventV0(_) => None,
                }
            }
            // No specific value name for these yet.
            ScType::Val => None,
        }
    }

    fn arg_value_udt(&self, strukt: &ScSpecUdtStructV0, depth: usize) -> Option<String> {
        let inner = strukt
            .fields
            .iter()
            .map(|f| (f.name.to_utf8_string_lossy(), &f.type_))
            .map(|(name, type_)| {
                let type_ = self.arg_value_name(type_, depth + 1)?;
                Some(format!("{name}: {type_}"))
            })
            .collect::<Option<Vec<_>>>()?
            .join(", ");
        Some(format!("{{ {inner} }}"))
    }

    fn arg_value_union(&self, union: &ScSpecUdtUnionV0, depth: usize) -> Option<String> {
        union
            .cases
            .iter()
            .map(|f| {
                Some(match f {
                    ScSpecUdtUnionCaseV0::VoidV0(ScSpecUdtUnionCaseVoidV0 { name, .. }) => {
                        name.to_utf8_string_lossy()
                    }
                    ScSpecUdtUnionCaseV0::TupleV0(ScSpecUdtUnionCaseTupleV0 {
                        name,
                        type_,
                        ..
                    }) => {
                        if depth > 1 {
                            match &type_[0] {
                                ScType::Vec(type_vec) => {
                                    let element_type = type_vec.element_type.clone();
                                    if let ScType::Udt(udt_type) = *element_type {
                                        return Some(udt_type.name.to_utf8_string_lossy());
                                    }
                                }
                                _ => {
                                    return Some(format!(
                                        "{}(ScSpecTypeDef::{})",
                                        name.to_utf8_string_lossy(),
                                        type_[0].name()
                                    ))
                                }
                            }
                            format!("{}({})", name.to_utf8_string_lossy(), type_[0].name())
                        } else {
                            format!(
                                "{}({})",
                                name.to_utf8_string_lossy(),
                                type_
                                    .iter()
                                    .map(|type_| self.arg_value_name(type_, depth + 1))
                                    .collect::<Option<Vec<String>>>()?
                                    .join(",")
                            )
                        }
                    }
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(|v| v.join(" | "))
    }
}

fn arg_value_enum(enum_: &ScSpecUdtEnumV0) -> String {
    enum_
        .cases
        .iter()
        .map(|case| case.value.to_string())
        .join(" | ")
}

// Example implementation
impl Spec {
    #[must_use]
    pub fn example(&self, depth: usize, type_: &ScType) -> Option<String> {
        #[allow(clippy::match_same_arms)]
        match type_ {
            ScType::U64 => Some("1".to_string()),
            ScType::I64 => Some("1".to_string()),
            ScType::U128 => Some("\"1\"".to_string()),
            ScType::I128 => Some("\"1\"".to_string()),
            ScType::U32 => Some("1".to_string()),
            ScType::I32 => Some("1".to_string()),
            ScType::Bool => Some("true".to_string()),
            ScType::Symbol => Some("\"hello\"".to_string()),
            ScType::Error => Some("Error".to_string()),
            ScType::Bytes => Some("\"0000000000000000\"".to_string()),
            ScType::Address => {
                Some("\"GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF\"".to_string())
            }
            ScType::Void => Some("null".to_string()),
            ScType::Timepoint => Some("1743010492".to_string()),
            ScType::Duration => Some("1".to_string()),
            ScType::U256 => Some("\"1\"".to_string()),
            ScType::I256 => Some("\"1\"".to_string()),
            ScType::String => Some("\"hello world\"".to_string()),
            ScType::Option(val) => {
                let ScSpecTypeOption { value_type } = val.as_ref();
                self.example(depth, value_type.as_ref())
            }
            ScType::Vec(val) => {
                let ScSpecTypeVec { element_type } = val.as_ref();
                let inner = self.example(depth, element_type.as_ref())?;
                Some(format!("[ {inner} ]"))
            }
            ScType::Result(val) => {
                let ScSpecTypeResult {
                    ok_type,
                    error_type,
                } = val.as_ref();
                let ok = self.example(depth, ok_type.as_ref())?;
                let error = self.example(depth, error_type.as_ref())?;
                Some(format!("Result<{ok}, {error}>"))
            }
            ScType::Tuple(val) => {
                let ScSpecTypeTuple { value_types } = val.as_ref();
                let names = value_types
                    .iter()
                    .map(|t| self.example(depth, t))
                    .collect::<Option<Vec<_>>>()?
                    .join(", ");
                Some(format!("[{names}]"))
            }
            ScType::Map(map) => {
                let ScSpecTypeMap {
                    key_type,
                    value_type,
                } = map.as_ref();
                let (mut key, val) = (
                    self.example(depth, key_type.as_ref())?,
                    self.example(depth, value_type.as_ref())?,
                );
                if !matches!(key_type.as_ref(), ScType::Symbol) {
                    key = format!("\"{key}\"");
                }
                Some(format!("{{ {key}: {val} }}"))
            }
            ScType::BytesN(n) => {
                let n = n.n as usize;
                let res = "00".repeat(n);
                Some(format!("\"{res}\""))
            }
            ScType::Udt(ScSpecTypeUdt { name }) => {
                self.example_udts(depth, name.to_utf8_string_lossy().as_ref())
            }
            ScType::MuxedAddress => {
                Some("\"GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF\"".to_string())
            }
            // No specific value name for these yet.
            ScType::Val => None,
        }
    }

    fn example_udts(&self, depth: usize, name: &str) -> Option<String> {
        if depth > 2 {
            return Some(name.to_string());
        }

        let depth = depth + 1;
        let built = match self.find(name).ok() {
            Some(ScSpecEntry::UdtStructV0(strukt)) => {
                // Check if a tuple strukt and handle it just as a tuple going forward
                let build_struct = if !strukt.fields.is_empty()
                    && strukt.fields[0].name.to_utf8_string_lossy() == "0"
                {
                    let value_types = strukt
                        .fields
                        .iter()
                        .map(|f| f.type_.clone())
                        .collect::<Vec<_>>()
                        .try_into()
                        .ok()?;
                    self.example(
                        depth,
                        &ScType::Tuple(Box::new(ScSpecTypeTuple { value_types })),
                    )
                } else {
                    let inner = strukt
                        .fields
                        .iter()
                        .map(|f| (f.name.to_utf8_string_lossy(), &f.type_))
                        .map(|(name, type_)| {
                            let type_ = self.example(depth, type_)?;
                            let name = format!(r#""{name}""#);
                            Some(format!("{name}: {type_}"))
                        })
                        .collect::<Option<Vec<_>>>()?
                        .join(", ");
                    Some(format!(r"{{ {inner} }}"))
                };
                build_struct
            }
            Some(ScSpecEntry::UdtUnionV0(union)) => self.example_union(depth, union),
            Some(ScSpecEntry::UdtEnumV0(enum_)) => {
                enum_.cases.iter().next().map(|c| c.value.to_string())
            }
            Some(
                ScSpecEntry::FunctionV0(_)
                | ScSpecEntry::UdtErrorEnumV0(_)
                | ScSpecEntry::EventV0(_),
            )
            | None => None,
        };

        built
    }

    fn example_union(&self, depth: usize, union: &ScSpecUdtUnionV0) -> Option<String> {
        let res = union
            .cases
            .iter()
            .map(|case| match case {
                ScSpecUdtUnionCaseV0::VoidV0(ScSpecUdtUnionCaseVoidV0 { name, .. }) => {
                    Some(format!("\"{}\"", name.to_utf8_string_lossy()))
                }
                ScSpecUdtUnionCaseV0::TupleV0(ScSpecUdtUnionCaseTupleV0 {
                    name, type_, ..
                }) => {
                    if type_.len() == 1 {
                        let single = self.example(depth, &type_[0])?;
                        Some(format!("{{\"{}\":{single}}}", name.to_utf8_string_lossy()))
                    } else {
                        let names = type_
                            .iter()
                            .map(|t| self.example(depth, t))
                            .collect::<Option<Vec<_>>>()?
                            .join(", ");
                        Some(format!("{{\"{}\":[{names}]}}", name.to_utf8_string_lossy()))
                    }
                }
            })
            .collect::<Option<Vec<_>>>()?;
        Some(res.join("|"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stellar_xdr::{Duration, ScMap, ScSpecTypeBytesN, TimePoint};

    const CUSTOM_TYPES_WASM: &[u8] =
        include_bytes!("../../../../target/wasm32v1-none/test-wasms/test_custom_types.wasm");

    fn get_custom_types_spec() -> Spec {
        Spec::from_wasm(CUSTOM_TYPES_WASM).unwrap()
    }

    #[test]
    fn test_bool_conversion() {
        let as_str = "true";
        let parsed = from_string_primitive(as_str, &ScType::Bool).unwrap();
        let expected = ScVal::Bool(true);
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_null_conversion() {
        let as_str = "null";
        let parsed = from_string_primitive(
            as_str,
            &ScType::Option(Box::new(ScSpecTypeOption {
                value_type: Box::new(ScType::Bool),
            })),
        )
        .unwrap();
        let expected = ScVal::Void;
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_u32_conversion() {
        let as_str = "42";
        let parsed = from_string_primitive(as_str, &ScType::U32).unwrap();
        let expected = ScVal::U32(42);
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_i32_conversion() {
        let as_str = "-42";
        let parsed = from_string_primitive(as_str, &ScType::I32).unwrap();
        let expected = ScVal::I32(-42);
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_u64_conversion() {
        let as_str = "42000000000";
        let parsed = from_string_primitive(as_str, &ScType::U64).unwrap();
        let expected = ScVal::U64(42_000_000_000);
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    fn test_u128_conversion() {
        let as_str = "340000000000000000000000000000000000000";
        let parsed = from_string_primitive(as_str, &ScType::U128).unwrap();
        let b = 340_000_000_000_000_000_000_000_000_000_000_000_000u128;
        let expected = ScVal::U128(UInt128Parts {
            hi: (b >> 64) as u64,
            lo: b as u64,
        });
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    fn test_u256_conversion() {
        let as_str = "340000000000000000000000000000000000000";
        let parsed = from_string_primitive(as_str, &ScType::U256).unwrap();
        let b = 340_000_000_000_000_000_000_000_000_000_000_000_000u128;
        let expected = ScVal::U256(UInt256Parts {
            hi_hi: 0,
            hi_lo: 0,
            lo_hi: (b >> 64) as u64,
            lo_lo: b as u64,
        });
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    #[allow(clippy::cast_sign_loss)]
    fn test_i128_conversion() {
        let as_str = "-170000000000000000000000000000000000000";
        let parsed = from_string_primitive(as_str, &ScType::I128).unwrap();
        let b = -170_000_000_000_000_000_000_000_000_000_000_000_000i128;
        let expected = ScVal::I128(Int128Parts {
            hi: (b >> 64) as i64,
            lo: b as u64,
        });
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    #[allow(clippy::cast_possible_truncation)]
    #[allow(clippy::cast_sign_loss)]
    fn test_i256_conversion() {
        let as_str = "-170000000000000000000000000000000000000";
        let parsed = from_string_primitive(as_str, &ScType::I256).unwrap();
        let b = -170_000_000_000_000_000_000_000_000_000_000_000_000i128;
        let expected = ScVal::I256(Int256Parts {
            hi_hi: -1,
            hi_lo: u64::MAX,
            lo_hi: (b >> 64) as u64,
            lo_lo: b as u64,
        });
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytes_conversion() {
        let as_str = "beefface";
        let parsed = from_string_primitive(as_str, &ScType::Bytes).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0xbe, 0xef, 0xfa, 0xce].try_into().unwrap()));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytes_conversion_when_hex_is_all_numbers() {
        let as_str = "4554";
        let parsed = from_string_primitive(as_str, &ScType::Bytes).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0x45, 0x54].try_into().unwrap()));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytesn_conversion() {
        let as_str = "beefface";
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 4 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0xbe, 0xef, 0xfa, 0xce].try_into().unwrap()));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytesn_conversion_when_hex_is_all_numbers() {
        let as_str = "4554";
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 2 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0x45, 0x54].try_into().unwrap()));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytesn_32_conversion_all_digit_hex() {
        let as_str = "4142434400000000000000000000000000000000000000000000000000000000";
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 32 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(
            vec![
                0x41, 0x42, 0x43, 0x44, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00,
            ]
            .try_into()
            .unwrap(),
        ));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytes_conversion_json_quoted_hex() {
        // JSON-quoted string input: serde_json parses as Value::String, should still work
        let as_str = r#""beefface""#;
        let parsed = from_string_primitive(as_str, &ScType::Bytes).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0xbe, 0xef, 0xfa, 0xce].try_into().unwrap()));
        assert_eq!(parsed, expected);
    }

    #[test]
    fn test_bytes_conversion_json_quoted_all_digit_hex() {
        // JSON-quoted all-digit hex: serde_json parses as Value::String (not Number), should work
        let as_str = r#""4554""#;
        let parsed = from_string_primitive(as_str, &ScType::Bytes).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0x45, 0x54].try_into().unwrap()));
        assert_eq!(parsed, expected);
    }

    #[test]
    fn test_bytesn_conversion_json_quoted_all_digit_hex() {
        // JSON-quoted all-digit hex for BytesN
        let as_str = r#""4554""#;
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 2 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0x45, 0x54].try_into().unwrap()));
        assert_eq!(parsed, expected);
    }

    #[test]
    fn test_bytes_conversion_all_digit_hex_trailing_zeros() {
        // All-digit hex ending in zeros — valid JSON number (no leading zero issue)
        let as_str = "1234567890";
        let parsed = from_string_primitive(as_str, &ScType::Bytes).unwrap();
        let expected = ScVal::Bytes(ScBytes(
            vec![0x12, 0x34, 0x56, 0x78, 0x90].try_into().unwrap(),
        ));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytesn_conversion_all_digit_hex_trailing_zeros() {
        // All-digit hex ending in zeros for BytesN
        let as_str = "1234567890";
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 5 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(
            vec![0x12, 0x34, 0x56, 0x78, 0x90].try_into().unwrap(),
        ));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytes_conversion_single_byte_all_digits() {
        // "10" is a valid JSON number, but should be parsed as hex [0x10]
        let as_str = "10";
        let parsed = from_string_primitive(as_str, &ScType::Bytes).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0x10].try_into().unwrap()));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytesn_conversion_single_byte_all_digits() {
        // "10" is a valid JSON number, but should be parsed as hex [0x10] for BytesN<1>
        let as_str = "10";
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 1 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0x10].try_into().unwrap()));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_bytes_conversion_array_input() {
        // Array of byte values should also work
        let as_str = "[190,239,250,206]";
        let parsed = from_string_primitive(as_str, &ScType::Bytes).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0xbe, 0xef, 0xfa, 0xce].try_into().unwrap()));
        assert_eq!(parsed, expected);
    }

    #[test]
    fn test_bytesn_conversion_array_input() {
        // Array of byte values should also work for BytesN
        let as_str = "[190,239,250,206]";
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 4 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(vec![0xbe, 0xef, 0xfa, 0xce].try_into().unwrap()));
        assert_eq!(parsed, expected);
    }

    #[test]
    fn raw_value_of_wrong_type_is_rejected() {
        let spec = Spec::default();
        let vec_u32 = ScType::Vec(Box::new(stellar_xdr::ScSpecTypeVec {
            element_type: Box::new(ScType::U32),
        }));
        // A typed object naming a different type used to be accepted and sent,
        // after which printing the result panicked.
        assert!(spec
            .from_string(r#"[{"u64":"5"},{"symbol":"x"},{"u32":3}]"#, &vec_u32)
            .is_err());
        assert!(spec.from_string(r#"{"u64":"5"}"#, &ScType::U32).is_err());
        assert!(spec
            .from_string(r#"{"vec":[{"u64":"5"}]}"#, &vec_u32)
            .is_err());
        assert!(spec
            .from_string(
                r#"[{"duration":"5"}]"#,
                &ScType::Vec(Box::new(stellar_xdr::ScSpecTypeVec {
                    element_type: Box::new(ScType::Timepoint),
                }))
            )
            .is_err());
    }

    #[test]
    fn raw_value_of_matching_type_is_accepted() {
        let spec = Spec::default();
        let vec_u32 = ScType::Vec(Box::new(stellar_xdr::ScSpecTypeVec {
            element_type: Box::new(ScType::U32),
        }));
        assert_eq!(
            spec.from_string(r#"[{"u32":3}]"#, &vec_u32).unwrap(),
            ScVal::Vec(Some(vec![ScVal::U32(3)].try_into().unwrap()))
        );
        assert_eq!(
            spec.from_string(r#"{"u32":3}"#, &ScType::Val).unwrap(),
            ScVal::U32(3)
        );
        assert_eq!(
            spec.from_string(r#"{"u64":"5"}"#, &ScType::Val).unwrap(),
            ScVal::U64(5)
        );
        let vec_tp = ScType::Vec(Box::new(stellar_xdr::ScSpecTypeVec {
            element_type: Box::new(ScType::Timepoint),
        }));
        assert_eq!(
            spec.from_string(r#"[{"timepoint":"1743010492"}]"#, &vec_tp)
                .unwrap(),
            ScVal::Vec(Some(
                vec![ScVal::Timepoint(TimePoint::from(1_743_010_492u64))]
                    .try_into()
                    .unwrap()
            ))
        );
    }

    #[test]
    fn mismatched_result_is_an_error_not_a_panic() {
        let spec = Spec::default();
        let vec_u32 = ScType::Vec(Box::new(stellar_xdr::ScSpecTypeVec {
            element_type: Box::new(ScType::U32),
        }));
        let stored = ScVal::Vec(Some(vec![ScVal::U64(5), ScVal::U32(3)].try_into().unwrap()));
        assert!(matches!(
            spec.xdr_to_json(&stored, &vec_u32),
            Err(Error::InvalidPair(ScVal::U64(5), ScType::U32))
        ));
        assert!(spec
            .sc_object_to_json(
                &ScVal::Bytes(ScBytes::default()),
                &ScType::Udt(ScSpecTypeUdt {
                    name: "Missing".try_into().unwrap(),
                })
            )
            .is_err());
    }

    #[test]
    fn test_bytes_from_json_number() {
        // Value::Number for Bytes should return an error (hex data must be quoted strings)
        let val = Value::Number(serde_json::Number::from(4554u64));
        let result = from_json_primitives(&val, &ScType::Bytes);
        assert!(result.is_err());
    }

    #[test]
    fn test_bytesn_from_json_number() {
        // Value::Number for BytesN should return an error (hex data must be quoted strings)
        let val = Value::Number(serde_json::Number::from(4554u64));
        let result = from_json_primitives(&val, &ScType::BytesN(ScSpecTypeBytesN { n: 2 }));
        assert!(result.is_err());
    }

    #[test]
    fn test_bytes_from_json_number_single_byte() {
        // Value::Number for Bytes should return an error even for small values
        let val = Value::Number(serde_json::Number::from(10u64));
        let result = from_json_primitives(&val, &ScType::Bytes);
        assert!(result.is_err());
    }

    #[test]
    fn test_bytes_vec_with_all_digit_hex() {
        // Quoted hex strings inside a Vec should work
        let as_str = r#"["4554"]"#;
        let parsed = from_string_primitive(
            as_str,
            &ScType::Vec(Box::new(ScSpecTypeVec {
                element_type: Box::new(ScType::Bytes),
            })),
        )
        .unwrap();
        let expected = ScVal::Vec(Some(ScVec::from(
            VecM::try_from(vec![ScVal::Bytes(ScBytes(
                vec![0x45, 0x54].try_into().unwrap(),
            ))])
            .unwrap(),
        )));
        assert_eq!(parsed, expected);
    }

    #[test]
    fn test_bytes_vec_with_numeric_element() {
        // Bare numbers inside a Vec<Bytes> should error (hex data must be quoted)
        let as_str = "[4554]";
        let result = from_string_primitive(
            as_str,
            &ScType::Vec(Box::new(ScSpecTypeVec {
                element_type: Box::new(ScType::Bytes),
            })),
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_bytesn_32_conversion() {
        let as_str = "9af73e7070f88107cf6a03d8410caecf25fd9da24521edc076c25d559e6b4c87";
        let parsed =
            from_string_primitive(as_str, &ScType::BytesN(ScSpecTypeBytesN { n: 32 })).unwrap();
        let expected = ScVal::Bytes(ScBytes(
            vec![
                0x9a, 0xf7, 0x3e, 0x70, 0x70, 0xf8, 0x81, 0x07, 0xcf, 0x6a, 0x03, 0xd8, 0x41, 0x0c,
                0xae, 0xcf, 0x25, 0xfd, 0x9d, 0xa2, 0x45, 0x21, 0xed, 0xc0, 0x76, 0xc2, 0x5d, 0x55,
                0x9e, 0x6b, 0x4c, 0x87,
            ]
            .try_into()
            .unwrap(),
        ));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_timepoint_conversion() {
        let as_str = "1760501234";
        let parsed = from_string_primitive(as_str, &ScType::Timepoint).unwrap();
        let expected = ScVal::Timepoint(TimePoint::from(1_760_501_234u64));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_duration_conversion() {
        let as_str = "1234567";
        let parsed = from_string_primitive(as_str, &ScType::Duration).unwrap();
        let expected = ScVal::Duration(Duration::from(1_234_567u64));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_address_conversion() {
        let as_str = "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABSC4";
        let parsed = from_string_primitive(as_str, &ScType::Address).unwrap();
        let expected = ScVal::Address(ScAddress::Contract(ContractId(Hash([0; 32]))));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("\"{as_str}\""));
    }

    #[test]
    fn test_symbol_conversion() {
        let as_str = "hello";
        let parsed = from_string_primitive(&format!("\"{as_str}\""), &ScType::Symbol).unwrap();
        let expected = ScVal::Symbol("hello".try_into().unwrap());
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_symbol_conversion_with_no_quotation_marks() {
        let as_str = "hello";
        let parsed = from_string_primitive(as_str, &ScType::Symbol).unwrap();
        let expected = ScVal::Symbol("hello".try_into().unwrap());
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_optional_symbol_conversion_with_no_quotation_marks() {
        let as_str = "hello";
        let parsed = from_string_primitive(
            as_str,
            &ScType::Option(Box::new(ScSpecTypeOption {
                value_type: Box::new(ScType::Symbol),
            })),
        )
        .unwrap();
        let expected = ScVal::Symbol("hello".try_into().unwrap());
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_optional_bool_conversion() {
        let as_str = "true";
        let parsed = from_string_primitive(
            as_str,
            &ScType::Option(Box::new(ScSpecTypeOption {
                value_type: Box::new(ScType::Bool),
            })),
        )
        .unwrap();
        let expected = ScVal::Bool(true);
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_vec_conversion() {
        let as_str = "[12345,67890,42000000000]";
        let parsed = from_string_primitive(
            as_str,
            &ScType::Vec(Box::new(ScSpecTypeVec {
                element_type: Box::new(ScType::U64),
            })),
        )
        .unwrap();
        let expected = ScVal::Vec(Some(ScVec::from(
            VecM::try_from(vec![
                ScVal::U64(12345),
                ScVal::U64(67890),
                ScVal::U64(42_000_000_000),
            ])
            .unwrap(),
        )));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_tuple_conversion() {
        let as_str = r#"["hello",1]"#;
        let parsed = from_string_primitive(
            as_str,
            &ScType::Tuple(Box::new(ScSpecTypeTuple {
                value_types: VecM::try_from(vec![ScType::Symbol, ScType::U64]).unwrap(),
            })),
        )
        .unwrap();
        let expected = ScVal::Vec(Some(ScVec::from(
            VecM::try_from(vec![
                ScVal::Symbol("hello".try_into().unwrap()),
                ScVal::U64(1),
            ])
            .unwrap(),
        )));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_udt_struct_conversion() {
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("strukt").unwrap().inputs[0].type_;
        let as_str = r#"{"a":42,"b":false,"c":"world"}"#;
        let parsed = spec.from_string(as_str, type_).unwrap();
        let expected = ScVal::Map(Some(
            ScMap::sorted_from(vec![
                ScMapEntry {
                    key: ScVal::Symbol("a".try_into().unwrap()),
                    val: ScVal::U32(42),
                },
                ScMapEntry {
                    key: ScVal::Symbol("b".try_into().unwrap()),
                    val: ScVal::Bool(false),
                },
                ScMapEntry {
                    key: ScVal::Symbol("c".try_into().unwrap()),
                    val: ScVal::Symbol("world".try_into().unwrap()),
                },
            ])
            .unwrap(),
        ));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), as_str);
    }

    #[test]
    fn test_udt_enum_conversion() {
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("simple").unwrap().inputs[0].type_;
        let as_str = "Second";
        let parsed = spec.from_string(as_str, type_).unwrap();
        let expected = ScVal::Vec(Some(ScVec::from(
            VecM::try_from(vec![ScVal::Symbol("Second".try_into().unwrap())]).unwrap(),
        )));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("[\"{as_str}\"]"));
    }

    #[test]
    fn parse_udt_const_enum_conversion() {
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("simple").unwrap().inputs[0].type_;
        let as_str = "Second";
        let parsed = spec.from_string(as_str, type_).unwrap();
        let expected = ScVal::Vec(Some(ScVec::from(
            VecM::try_from(vec![ScVal::Symbol("Second".try_into().unwrap())]).unwrap(),
        )));
        assert_eq!(parsed, expected);
        assert_eq!(to_string(&parsed).unwrap(), format!("[\"{as_str}\"]"));
    }

    #[test]
    fn malformed_tuple_struct_arg_errors_instead_of_panicking() {
        // Regression for https://github.com/stellar/stellar-cli/issues/2738: a
        // tuple struct argument given a JSON object with unexpected field names
        // (or too few positional keys) must return an error, not panic — this
        // path used to `.unwrap()` a missing positional key.
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("tuple_strukt").unwrap().inputs[0].type_;
        let err = spec.from_string(r#"{"a":1,"b":2}"#, type_).unwrap_err();
        assert!(matches!(err, Error::MissingKey(_)), "got {err:?}");
    }

    #[test]
    fn malformed_union_arg_errors_instead_of_panicking() {
        // Regression for https://github.com/stellar/stellar-cli/issues/2740: a
        // union argument that is neither a case name nor a single-key object
        // (here an empty object and a multi-key object) must return an error,
        // not panic — this path used to hit `todo!()`.
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("complex").unwrap().inputs[0].type_;
        for bad in [r"{}", r#"{"Struct":1,"Tuple":2}"#] {
            let err = spec.from_string(bad, type_).unwrap_err();
            assert!(
                matches!(err, Error::IllFormedEnum(_)),
                "input {bad}: got {err:?}"
            );
        }
    }

    #[test]
    fn malformed_union_tuple_case_errors_instead_of_panicking() {
        // Regression for https://github.com/stellar/stellar-cli/issues/2738
        // (union variant): a single-case union payload whose inner tuple object
        // has non-contiguous positional keys (here "0" and "2", missing "1") must
        // return an error, not panic — this positional conversion used to
        // `.unwrap()` the missing key inside `parse_union`.
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("complex").unwrap().inputs[0].type_;
        let err = spec
            .from_string(r#"{"Tuple":{"0":1,"2":2}}"#, type_)
            .unwrap_err();
        assert!(matches!(err, Error::MissingKey(_)), "got {err:?}");
    }

    #[test]
    fn union_tuple_case_wrong_arity_errors_instead_of_truncating() {
        // Regression for the arity gap flagged in PR #2747 review: a multi-field
        // union case given too few positional values (here `Asset`, which needs
        // two, given one) must return an error, not silently drop the missing
        // field via `zip` and produce an incomplete ScVal.
        // The first field is a valid address so it parses cleanly; only the
        // second (i128) is absent — exactly the case where `zip` would otherwise
        // silently truncate without any type error surfacing.
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("complex").unwrap().inputs[0].type_;
        let addr = "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABSC4";
        let err = spec
            .from_string(&format!(r#"{{"Asset":{{"0":"{addr}"}}}}"#), type_)
            .unwrap_err();
        assert!(matches!(err, Error::IllFormedEnum(_)), "got {err:?}");
    }

    #[test]
    fn malformed_const_enum_arg_errors_instead_of_panicking() {
        // Regression for https://github.com/stellar/stellar-cli/issues/2739: a
        // const (u32) enum argument given a string instead of a number must
        // return an error, not panic — this path used to hit `todo!()`.
        let spec = get_custom_types_spec();
        let type_ = &spec.find_function("card").unwrap().inputs[0].type_;
        let err = spec.from_string(r#""King""#, type_).unwrap_err();
        assert!(matches!(err, Error::InvalidUdtValue { .. }), "got {err:?}");
    }

    #[test]
    fn test_sc_address_from_json_strkey() {
        // All zero contract address
        match sc_address_from_json("CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABSC4") {
            Ok(addr) => assert_eq!(
                addr,
                ScVal::Address(ScAddress::Contract(ContractId(Hash([0; 32]))))
            ),
            Err(e) => panic!("Unexpected error: {e}"),
        }

        // Real contract address
        match sc_address_from_json("CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE") {
            Ok(addr) => assert_eq!(
                addr,
                ScVal::Address(ScAddress::Contract(ContractId::from(Hash([
                    0x36, 0x3e, 0xaa, 0x38, 0x67, 0x84, 0x1f, 0xba, 0xd0, 0xf4, 0xed, 0x88, 0xc7,
                    0x79, 0xe4, 0xfe, 0x66, 0xe5, 0x6a, 0x24, 0x70, 0xdc, 0x98, 0xc0, 0xec, 0x9c,
                    0x07, 0x3d, 0x05, 0xc7, 0xb1, 0x03,
                ]))))
            ),
            Err(e) => panic!("Unexpected error: {e}"),
        }

        // All zero user account address
        match sc_address_from_json("GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF") {
            Ok(addr) => assert_eq!(
                addr,
                ScVal::Address(ScAddress::Account(AccountId(
                    PublicKey::PublicKeyTypeEd25519([0; 32].into())
                )))
            ),
            Err(e) => panic!("Unexpected error: {e}"),
        }

        // Real user account address
        match sc_address_from_json("GA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQHES5") {
            Ok(addr) => assert_eq!(
                addr,
                ScVal::Address(ScAddress::Account(AccountId(
                    PublicKey::PublicKeyTypeEd25519(
                        [
                            0x36, 0x3e, 0xaa, 0x38, 0x67, 0x84, 0x1f, 0xba, 0xd0, 0xf4, 0xed, 0x88,
                            0xc7, 0x79, 0xe4, 0xfe, 0x66, 0xe5, 0x6a, 0x24, 0x70, 0xdc, 0x98, 0xc0,
                            0xec, 0x9c, 0x07, 0x3d, 0x05, 0xc7, 0xb1, 0x03,
                        ]
                        .into()
                    )
                )))
            ),
            Err(e) => panic!("Unexpected error: {e}"),
        }

        // MuxedAddress test
        match sc_address_from_json(
            "MA5XIGA5C7QTPTWXQHY6MCJRMTRZDOSHR6EFIBNDQTCQHG262N4GGGC2XZXD7G7EWH7U6",
        ) {
            Ok(addr) => {
                // This should parse successfully now
                assert!(matches!(addr, ScVal::Address(ScAddress::MuxedAccount(_))));
            }
            Err(e) => panic!("Unexpected error parsing MuxedAddress: {e}"),
        }
    }

    #[test]
    fn test_sc_address_json_strkey_muxed_roundtrip() {
        let muxed_address_str =
            "MA5XIGA5C7QTPTWXQHY6MCJRMTRZDOSHR6EFIBNDQTCQHG262N4GGGC2XZXD7G7EWH7U6";

        // First convert from JSON strkey to ScAddress, then convert back to JSON strkey using sc_address_to_json
        match sc_address_from_json(muxed_address_str) {
            Ok(ScVal::Address(address)) => {
                let json_result = sc_address_to_json(&address);
                assert_eq!(json_result, Value::String(muxed_address_str.to_string()));
            }
            Ok(_) => panic!("Expected ScVal::Address"),
            Err(e) => panic!("Unexpected error: {e}"),
        }
    }

    #[test]
    fn test_sc_muxed_address_from_json() {
        let expected_ed25519 = Uint256([
            0x3b, 0x74, 0x18, 0x1d, 0x17, 0xe1, 0x37, 0xce, 0xd7, 0x81, 0xf1, 0xe6, 0x09, 0x31,
            0x64, 0xe3, 0x91, 0xba, 0x47, 0x8f, 0x88, 0x54, 0x05, 0xa3, 0x84, 0xc5, 0x03, 0x9b,
            0x5e, 0xd3, 0x78, 0x63,
        ]);
        let expected_id = 1_754_924_385_537_090_737_u64;

        // Generate the muxed address from the expected values
        let muxed_addr = stellar_strkey::ed25519::MuxedAccount {
            ed25519: expected_ed25519.0,
            id: expected_id,
        }
        .to_string();

        // Test muxed address parsing
        match sc_address_from_json(&muxed_addr) {
            Ok(ScVal::Address(ScAddress::MuxedAccount(MuxedEd25519Account { ed25519, id }))) => {
                // Verify the actual content of the MuxedEd25519Account
                assert_eq!(ed25519, expected_ed25519);
                assert_eq!(id, expected_id);
            }
            Ok(_) => panic!("Expected ScVal::Address(ScAddress::MuxedAccount(_))"),
            Err(e) => panic!("Unexpected error parsing MuxedAddress: {e}"),
        }
    }

    #[test]
    fn test_sc_muxed_contract_address_roundtrip() {
        let expected_contract = [
            0x36, 0x3e, 0xaa, 0x38, 0x67, 0x84, 0x1f, 0xba, 0xd0, 0xf4, 0xed, 0x88, 0xc7, 0x79,
            0xe4, 0xfe, 0x66, 0xe5, 0x6a, 0x24, 0x70, 0xdc, 0x98, 0xc0, 0xec, 0x9c, 0x07, 0x3d,
            0x05, 0xc7, 0xb1, 0x03,
        ];
        let expected_id = 1_754_924_385_537_090_737_u64;

        let muxed_addr = format!(
            "{}",
            stellar_strkey::MuxedContract {
                contract_id: expected_contract,
                id: expected_id,
            }
        );

        match sc_address_from_json(&muxed_addr) {
            Ok(ScVal::Address(ScAddress::MuxedContract(MuxedContract {
                id,
                contract_id: ContractId(Hash(contract_id)),
            }))) => {
                assert_eq!(contract_id, expected_contract);
                assert_eq!(id, expected_id);
            }
            Ok(_) => panic!("Expected ScVal::Address(ScAddress::MuxedContract(_))"),
            Err(e) => panic!("Unexpected error parsing MuxedContract address: {e}"),
        }

        let address = ScAddress::MuxedContract(MuxedContract {
            id: expected_id,
            contract_id: ContractId(Hash(expected_contract)),
        });
        assert_eq!(sc_address_to_json(&address), Value::String(muxed_addr));
    }

    #[test]
    fn test_u128_conversions() {
        // Test basic positive value
        let val = 42u128;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test zero
        let val = 0u128;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test maximum value
        let val = u128::MAX;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test large value
        let val = 340_282_366_920_938_463_463_374_607_431_768_211_455u128;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);
    }

    #[test]
    fn test_i128_conversions() {
        // Test basic positive value
        let val = 42i128;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test basic negative value
        let val = -42i128;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test zero
        let val = 0i128;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test maximum value
        let val = i128::MAX;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test minimum value
        let val = i128::MIN;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test large negative value
        let val = -170_141_183_460_469_231_731_687_303_715_884_105_728i128;
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I128).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);
    }

    #[test]
    fn test_u256_conversions() {
        // Test basic positive value
        let val = "42";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test zero
        let val = "0";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test large value
        let val = "115792089237316195423570985008687907853269984665640564039457584007913129639935";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test hex format
        let val = "0xff";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U256).unwrap();
        let expected = Value::String("255".to_string());
        assert_eq!(to_json(&scval).unwrap(), expected);

        // Test hex format with 0x prefix
        let val = "0x1234567890abcdef";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::U256).unwrap();
        let expected = Value::String("1311768467294899695".to_string());
        assert_eq!(to_json(&scval).unwrap(), expected);
    }

    #[test]
    fn test_i256_conversions() {
        // Test basic positive value
        let val = "42";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test basic negative value
        let val = "-42";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test zero
        let val = "0";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test large positive value
        let val = "57896044618658097711785492504343953926634992332820282019728792003956564819967";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test large negative value
        let val = "-57896044618658097711785492504343953926634992332820282019728792003956564819968";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I256).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test hex format
        let val = "0xff";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I256).unwrap();
        let expected = Value::String("255".to_string());
        assert_eq!(to_json(&scval).unwrap(), expected);

        // Test negative hex format
        let val = "-0xff";
        let json_val = Value::String(val.to_string());
        let scval = from_json_primitives(&json_val, &ScType::I256).unwrap();
        let expected = Value::String("-255".to_string());
        assert_eq!(to_json(&scval).unwrap(), expected);
    }

    #[test]
    fn test_integer_conversion_edge_cases() {
        // Test invalid string for U128
        let json_val = Value::String("not_a_number".to_string());
        let result = from_json_primitives(&json_val, &ScType::U128);
        assert!(result.is_err());

        // Test invalid string for I128
        let json_val = Value::String("not_a_number".to_string());
        let result = from_json_primitives(&json_val, &ScType::I128);
        assert!(result.is_err());

        // Test invalid string for U256
        let json_val = Value::String("not_a_number".to_string());
        let result = from_json_primitives(&json_val, &ScType::U256);
        assert!(result.is_err());

        // Test invalid string for I256
        let json_val = Value::String("not_a_number".to_string());
        let result = from_json_primitives(&json_val, &ScType::I256);
        assert!(result.is_err());

        // Test negative value for U128 (should fail)
        let json_val = Value::String("-42".to_string());
        let result = from_json_primitives(&json_val, &ScType::U128);
        assert!(result.is_err());

        // Test negative value for U256 (should fail)
        let json_val = Value::String("-42".to_string());
        let result = from_json_primitives(&json_val, &ScType::U256);
        assert!(result.is_err());
    }

    #[test]
    fn test_numeric_extremes() {
        // Test U32 maximum
        let val = u32::MAX;
        let json_val = Value::Number(val.into());
        let scval = from_json_primitives(&json_val, &ScType::U32).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test I32 minimum and maximum
        let val = i32::MIN;
        let json_val = Value::Number(val.into());
        let scval = from_json_primitives(&json_val, &ScType::I32).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        let val = i32::MAX;
        let json_val = Value::Number(val.into());
        let scval = from_json_primitives(&json_val, &ScType::I32).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test U64 maximum
        let val = u64::MAX;
        let json_val = Value::Number(val.into());
        let scval = from_json_primitives(&json_val, &ScType::U64).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        // Test I64 minimum and maximum
        let val = i64::MIN;
        let json_val = Value::Number(val.into());
        let scval = from_json_primitives(&json_val, &ScType::I64).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);

        let val = i64::MAX;
        let json_val = Value::Number(val.into());
        let scval = from_json_primitives(&json_val, &ScType::I64).unwrap();
        assert_eq!(to_json(&scval).unwrap(), json_val);
    }

    fn make_test_event_spec(name: &str) -> ScSpecEventV0 {
        ScSpecEventV0 {
            doc: StringM::default(),
            lib: StringM::default(),
            name: name.try_into().unwrap(),
            prefix_topics: VecM::default(),
            params: VecM::default(),
            data_format: stellar_xdr::ScSpecEventDataFormat::SingleValue,
        }
    }

    fn make_spec_with_events_and_functions(
        events: Vec<ScSpecEventV0>,
        functions: Vec<ScSpecFunctionV0>,
    ) -> Spec {
        let mut entries: Vec<ScSpecEntry> = events.into_iter().map(ScSpecEntry::EventV0).collect();
        entries.extend(functions.into_iter().map(ScSpecEntry::FunctionV0));
        Spec::new(&entries)
    }

    fn make_test_function_spec(name: &str) -> ScSpecFunctionV0 {
        ScSpecFunctionV0 {
            doc: StringM::default(),
            name: ScSymbol(name.try_into().unwrap()),
            inputs: VecM::default(),
            outputs: VecM::default(),
        }
    }

    #[test]
    fn test_find_events_returns_all_events() {
        let events = vec![
            make_test_event_spec("transfer"),
            make_test_event_spec("approve"),
            make_test_event_spec("mint"),
        ];
        let spec = make_spec_with_events_and_functions(events, vec![]);

        let found_events: Vec<_> = spec.find_events().unwrap().collect();

        assert_eq!(found_events.len(), 3);
        assert_eq!(found_events[0].name.to_utf8_string_lossy(), "transfer");
        assert_eq!(found_events[1].name.to_utf8_string_lossy(), "approve");
        assert_eq!(found_events[2].name.to_utf8_string_lossy(), "mint");
    }

    #[test]
    fn test_find_events_excludes_non_events() {
        let events = vec![make_test_event_spec("transfer")];
        let functions = vec![make_test_function_spec("do_transfer")];
        let spec = make_spec_with_events_and_functions(events, functions);

        let found_events: Vec<_> = spec.find_events().unwrap().collect();

        assert_eq!(found_events.len(), 1);
        assert_eq!(found_events[0].name.to_utf8_string_lossy(), "transfer");
    }

    #[test]
    fn test_find_events_empty_spec() {
        let spec = make_spec_with_events_and_functions(vec![], vec![]);
        let found_events: Vec<_> = spec.find_events().unwrap().collect();
        assert_eq!(found_events, Vec::<&ScSpecEventV0>::new());
    }

    #[test]
    fn test_find_events_missing_spec() {
        let spec = Spec::default();
        let result = spec.find_events();
        assert!(result.is_err());
    }

    fn sc_string(s: &str) -> ScVal {
        ScVal::String(ScString(s.try_into().unwrap()))
    }

    #[test]
    fn test_string_from_number() {
        let parsed = from_string_primitive("5", &ScType::String).unwrap();
        assert_eq!(parsed, sc_string("5"));
    }

    #[test]
    fn test_string_from_bool() {
        let parsed = from_string_primitive("true", &ScType::String).unwrap();
        assert_eq!(parsed, sc_string("true"));
    }

    #[test]
    fn test_string_from_bare_word() {
        let parsed = from_string_primitive("hello", &ScType::String).unwrap();
        assert_eq!(parsed, sc_string("hello"));
    }

    #[test]
    fn test_string_from_json_quoted_string() {
        let parsed = from_string_primitive(r#""hello""#, &ScType::String).unwrap();
        assert_eq!(parsed, sc_string("hello"));
    }

    #[test]
    fn test_string_from_json_quoted_number_string() {
        let parsed = from_string_primitive(r#""5""#, &ScType::String).unwrap();
        assert_eq!(parsed, sc_string("5"));
    }

    #[test]
    fn test_sc_map_to_json_symbol_keys_not_double_encoded() {
        // Map<Symbol, u32>: Symbol keys should appear as plain strings in JSON output,
        // not double-encoded as "\"bar\"" (regression for
        // https://github.com/stellar/stellar-cli/issues/2421).
        let spec = Spec(None);
        let map_type = ScSpecTypeMap {
            key_type: Box::new(ScType::Symbol),
            value_type: Box::new(ScType::U32),
        };
        let sc_map = ScMap::sorted_from(vec![ScMapEntry {
            key: ScVal::Symbol(ScSymbol("bar".try_into().unwrap())),
            val: ScVal::U32(1),
        }])
        .unwrap();

        let json = spec.sc_map_to_json(&sc_map, &map_type).unwrap();
        assert_eq!(json.to_string(), r#"{"bar":1}"#);
    }

    #[test]
    fn test_sc_map_to_json_string_keys_not_double_encoded() {
        // Map<String, u32>: String keys should also appear as plain strings in JSON output.
        let spec = Spec(None);
        let map_type = ScSpecTypeMap {
            key_type: Box::new(ScType::String),
            value_type: Box::new(ScType::U32),
        };
        let sc_map = ScMap::sorted_from(vec![ScMapEntry {
            key: ScVal::String(ScString("foo".try_into().unwrap())),
            val: ScVal::U32(2),
        }])
        .unwrap();

        let json = spec.sc_map_to_json(&sc_map, &map_type).unwrap();
        assert_eq!(json.to_string(), r#"{"foo":2}"#);
    }

    #[test]
    fn test_xdr_to_json_bytes_with_val_type() {
        // Regression test for https://github.com/stellar/stellar-cli/issues/2469
        // When a contract function returns ScType::Val and the runtime value is
        // ScVal::Bytes (e.g. BytesN<32>), xdr_to_json should succeed instead of
        // panicking with "doesn't have a matching Val".
        let spec = Spec(None);
        let bytes_val = ScVal::Bytes(ScBytes(
            vec![
                0x05, 0x5e, 0xf8, 0x16, 0x22, 0x3e, 0xe5, 0x21, 0x6b, 0x18, 0xc2, 0xdf, 0x00, 0xd6,
                0x15, 0xee, 0x08, 0x9a, 0x8e, 0xf1, 0x1b, 0x92, 0x7a, 0x76, 0x4e, 0x4f, 0x5d, 0x6c,
                0x0c, 0xb4, 0xf4, 0xc7,
            ]
            .try_into()
            .unwrap(),
        ));
        let result = spec.xdr_to_json(&bytes_val, &ScType::Val);
        assert_eq!(
            result.unwrap(),
            Value::String(
                "055ef816223ee5216b18c2df00d615ee089a8ef11b927a764e4f5d6c0cb4f4c7".to_string()
            )
        );
    }

    #[test]
    fn test_xdr_to_json_map_with_val_type() {
        // ScVal::Map with ScType::Val should delegate to to_json, not sc_object_to_json.
        let spec = Spec(None);
        let map_val = ScVal::Map(Some(
            ScMap::sorted_from(vec![ScMapEntry {
                key: ScVal::Symbol(ScSymbol("key".try_into().unwrap())),
                val: ScVal::U32(42),
            }])
            .unwrap(),
        ));
        let result = spec.xdr_to_json(&map_val, &ScType::Val);
        assert!(result.is_ok(), "Map with ScType::Val should not error");
    }

    #[test]
    fn test_xdr_to_json_vec_with_val_type() {
        // ScVal::Vec with ScType::Val should delegate to to_json, not sc_object_to_json.
        let spec = Spec(None);
        let vec_val = ScVal::Vec(Some(
            ScVec::try_from(vec![ScVal::U32(1), ScVal::U32(2)]).unwrap(),
        ));
        let result = spec.xdr_to_json(&vec_val, &ScType::Val);
        assert!(result.is_ok(), "Vec with ScType::Val should not error");
    }

    #[test]
    fn test_xdr_to_json_u32_with_val_type() {
        // ScVal::U32 with ScType::Val should delegate to to_json, not sc_object_to_json.
        let spec = Spec(None);
        let result = spec.xdr_to_json(&ScVal::U32(100), &ScType::Val);
        assert_eq!(result.unwrap(), Value::Number(100.into()));
    }

    #[test]
    fn missing_entry_via_find_strips_control_chars() {
        let spec = Spec::new(&[]);
        let err = spec.find("evil\x1b[31mname").unwrap_err();
        crate::test_utils::assert_no_control_chars(&format!("{err}"));
    }

    #[test]
    fn missing_entry_via_find_function_strips_control_chars() {
        let spec = Spec::new(&[]);
        let err = spec.find_function("evil\x1b[2J").unwrap_err();
        crate::test_utils::assert_no_control_chars(&format!("{err}"));
    }
}
