/// Codec trait for raw-record protobuf encoding/decoding.
pub trait RawRecordCodec: Send + Sync + std::fmt::Debug {
    fn append_delimited(
        &self,
        buf: &mut Vec<u8>,
        record: &crate::contract::storage::RawRecord,
    ) -> crate::SFResult<()>;
    fn decode_all_delimited(
        &self,
        bytes: &[u8],
    ) -> crate::SFResult<Vec<crate::contract::storage::RawRecord>>;
    fn decode_record(&self, bytes: &[u8]) -> crate::SFResult<crate::contract::storage::RawRecord>;
}
