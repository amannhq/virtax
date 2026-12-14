#[derive(Clone, PartialEq, prost::Message)]
pub struct Signed {
    #[prost(uint32, tag = "1")]
    pub key: u32,
    #[prost(bytes = "vec", tag = "2")]
    pub payload: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    pub signature: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Payload {
    #[prost(uint32, tag = "1")]
    pub format: u32,
    #[prost(bytes = "vec", tag = "2")]
    pub id: Vec<u8>,
    #[prost(string, tag = "3")]
    pub licensee: String,
    #[prost(int64, tag = "4")]
    pub issued: i64,
    #[prost(int64, tag = "5")]
    pub expires: i64,
    #[prost(string, optional, tag = "6")]
    pub cluster: Option<String>,
    #[prost(uint32, tag = "7")]
    pub grace_days: u32,
    #[prost(uint32, tag = "8")]
    pub terms: u32,
    #[prost(uint32, repeated, tag = "10")]
    pub features: Vec<u32>,
}
