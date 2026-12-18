//! A reader for the OpenStreetMap PBF format (`fileformat.proto`,
//! `osmformat.proto`): the part the `osm_pbf` driver reads.
//!
//! It replaces the `osmpbf` crate, whose every release pins `memmap2 0.5`
//! (unsound: RUSTSEC-2026-0186), and keeps its semantics so the extract is
//! unchanged:
//!
//! - a file is a sequence of blobs, each a 4-byte big-endian header length,
//!   a `BlobHeader` (at most 64 KiB) and a `Blob` of `datasize` bytes; the
//!   end of the file between two blobs ends the iteration, and the first
//!   error ends it too;
//! - a blob holds `raw` or `zlib_data` (other compressions are an error),
//!   at most 32 MiB as stored and once inflated (larger is an error, refused
//!   before it is read or inflated further);
//! - each group yields its dense nodes, then nodes, then ways, then
//!   relations; ids, coordinates, way refs and member ids are delta-decoded
//!   where the format says so;
//! - the delta sums and coordinate arithmetic wrap on overflow (as a
//!   release build of `osmpbf` did), so a malformed block gives wrong
//!   numbers, never a panic;
//! - coordinates are `offset + granularity * value` nanodegrees (granularity
//!   100 and offsets 0 unless the block says otherwise); degrees are
//!   `1e-9 * nanodegrees`, decimicrodegrees `nanodegrees / 100`;
//! - a tag whose key or value is out of the string table or not UTF-8 ends
//!   that element's tags; a member role that cannot be read is an error the
//!   caller handles.
//!
//! The messages are declared here with `prost` (no build script, no
//! `protoc`); fields the driver does not read are skipped while decoding.

use std::fs::File;
use std::io::{BufReader, ErrorKind, Read};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail, ensure};
use flate2::read::ZlibDecoder;
use prost::Message;

/// Largest `BlobHeader` accepted (bytes, exclusive).
const MAX_BLOB_HEADER_SIZE: u64 = 64 * 1024;
/// Largest blob message once inflated (bytes).
const MAX_BLOB_MESSAGE_SIZE: u64 = 32 * 1024 * 1024;

/// The protobuf messages, as declared by the OSM PBF format (proto2).
pub(crate) mod proto {
    use prost::Message;

    #[derive(Clone, PartialEq, Message)]
    pub struct BlobHeader {
        #[prost(string, required, tag = "1")]
        pub r#type: String,
        #[prost(int32, required, tag = "3")]
        pub datasize: i32,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Blob {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub raw: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "2")]
        pub raw_size: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "3")]
        pub zlib_data: Option<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct HeaderBlock {
        #[prost(int64, optional, tag = "32")]
        pub osmosis_replication_timestamp: Option<i64>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct PrimitiveBlock {
        #[prost(message, optional, tag = "1")]
        pub stringtable: Option<StringTable>,
        #[prost(message, repeated, tag = "2")]
        pub primitivegroup: Vec<PrimitiveGroup>,
        #[prost(int32, optional, tag = "17")]
        pub granularity: Option<i32>,
        #[prost(int64, optional, tag = "19")]
        pub lat_offset: Option<i64>,
        #[prost(int64, optional, tag = "20")]
        pub lon_offset: Option<i64>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct StringTable {
        #[prost(bytes = "vec", repeated, tag = "1")]
        pub s: Vec<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct PrimitiveGroup {
        #[prost(message, repeated, tag = "1")]
        pub nodes: Vec<Node>,
        #[prost(message, optional, tag = "2")]
        pub dense: Option<DenseNodes>,
        #[prost(message, repeated, tag = "3")]
        pub ways: Vec<Way>,
        #[prost(message, repeated, tag = "4")]
        pub relations: Vec<Relation>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Node {
        #[prost(sint64, required, tag = "1")]
        pub id: i64,
        #[prost(uint32, repeated, packed = "true", tag = "2")]
        pub keys: Vec<u32>,
        #[prost(uint32, repeated, packed = "true", tag = "3")]
        pub vals: Vec<u32>,
        #[prost(sint64, required, tag = "8")]
        pub lat: i64,
        #[prost(sint64, required, tag = "9")]
        pub lon: i64,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct DenseNodes {
        #[prost(sint64, repeated, packed = "true", tag = "1")]
        pub id: Vec<i64>,
        #[prost(sint64, repeated, packed = "true", tag = "8")]
        pub lat: Vec<i64>,
        #[prost(sint64, repeated, packed = "true", tag = "9")]
        pub lon: Vec<i64>,
        #[prost(int32, repeated, packed = "true", tag = "10")]
        pub keys_vals: Vec<i32>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Way {
        #[prost(int64, required, tag = "1")]
        pub id: i64,
        #[prost(uint32, repeated, packed = "true", tag = "2")]
        pub keys: Vec<u32>,
        #[prost(uint32, repeated, packed = "true", tag = "3")]
        pub vals: Vec<u32>,
        #[prost(sint64, repeated, packed = "true", tag = "8")]
        pub refs: Vec<i64>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Relation {
        #[prost(int64, required, tag = "1")]
        pub id: i64,
        #[prost(uint32, repeated, packed = "true", tag = "2")]
        pub keys: Vec<u32>,
        #[prost(uint32, repeated, packed = "true", tag = "3")]
        pub vals: Vec<u32>,
        #[prost(int32, repeated, packed = "true", tag = "8")]
        pub roles_sid: Vec<i32>,
        #[prost(sint64, repeated, packed = "true", tag = "9")]
        pub memids: Vec<i64>,
        /// `MemberType`: 0 node, 1 way, 2 relation.
        #[prost(int32, repeated, packed = "true", tag = "10")]
        pub types: Vec<i32>,
    }
}

/// Reads the blobs of a PBF file in order.
pub struct BlobReader<R> {
    reader: R,
    done: bool,
}

impl BlobReader<BufReader<File>> {
    /// Opens the file at `path`.
    pub fn from_path(path: &Path) -> Result<Self> {
        Ok(Self::new(BufReader::new(File::open(path)?)))
    }
}

impl<R: Read> BlobReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            done: false,
        }
    }

    fn read_blob(&mut self) -> Result<Option<Blob>> {
        let mut len = [0u8; 4];
        // The end of the file between two blobs ends the read; a file cut
        // inside the 4-byte size is truncated.
        let mut got = 0;
        while got < len.len() {
            match self.reader.read(&mut len[got..]) {
                Ok(0) if got == 0 => return Ok(None),
                Ok(0) => bail!("PBF file is truncated"),
                Ok(n) => got += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e).context("reading a PBF blob header size"),
            }
        }
        let header_size = u64::from(u32::from_be_bytes(len));
        ensure!(
            header_size < MAX_BLOB_HEADER_SIZE,
            "PBF blob header too big: {header_size} bytes"
        );
        let header =
            proto::BlobHeader::decode(read_exactly(&mut self.reader, header_size)?.as_slice())
                .context("decoding a PBF blob header")?;
        let size = u64::try_from(header.datasize)
            .map_err(|_| anyhow!("PBF blob size is negative: {}", header.datasize))?;
        ensure!(
            size < MAX_BLOB_MESSAGE_SIZE,
            "PBF blob too big: {size} bytes"
        );
        let blob = proto::Blob::decode(read_exactly(&mut self.reader, size)?.as_slice())
            .context("decoding a PBF blob")?;
        Ok(Some(Blob {
            kind: header.r#type,
            blob,
        }))
    }
}

/// Reads exactly `n` bytes (without trusting `n` for the allocation).
fn read_exactly(reader: &mut impl Read, n: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take(n).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 == n, "PBF file is truncated");
    Ok(buf)
}

impl<R: Read> Iterator for BlobReader<R> {
    type Item = Result<Blob>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.read_blob() {
            Ok(Some(blob)) => Some(Ok(blob)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

/// One blob of the file, not yet inflated.
pub struct Blob {
    kind: String,
    blob: proto::Blob,
}

/// What a blob holds.
pub enum BlobDecode {
    OsmHeader(HeaderBlock),
    OsmData(PrimitiveBlock),
    Unknown(String),
}

impl Blob {
    /// Inflates and decodes the blob by its header type.
    pub fn decode(&self) -> Result<BlobDecode> {
        Ok(match self.kind.as_str() {
            "OSMHeader" => BlobDecode::OsmHeader(HeaderBlock(self.message()?)),
            "OSMData" => BlobDecode::OsmData(PrimitiveBlock(self.message()?)),
            other => BlobDecode::Unknown(other.to_owned()),
        })
    }

    fn message<T: Message + Default>(&self) -> Result<T> {
        if let Some(raw) = &self.blob.raw {
            let size = raw.len() as u64;
            ensure!(
                size < MAX_BLOB_MESSAGE_SIZE,
                "PBF blob too big: {size} bytes"
            );
            T::decode(raw.as_slice()).context("decoding raw PBF blob data")
        } else if let Some(zlib) = &self.blob.zlib_data {
            let mut buf = Vec::new();
            ZlibDecoder::new(zlib.as_slice())
                .take(MAX_BLOB_MESSAGE_SIZE + 1)
                .read_to_end(&mut buf)
                .context("inflating PBF blob data")?;
            ensure!(
                (buf.len() as u64) <= MAX_BLOB_MESSAGE_SIZE,
                "PBF blob inflates past {MAX_BLOB_MESSAGE_SIZE} bytes"
            );
            T::decode(buf.as_slice()).context("decoding PBF blob zlib data")
        } else {
            bail!("PBF blob holds neither raw nor zlib data")
        }
    }
}

/// The file header.
pub struct HeaderBlock(proto::HeaderBlock);

impl HeaderBlock {
    /// Replication timestamp (seconds since the epoch), when the file has one.
    pub fn osmosis_replication_timestamp(&self) -> Option<i64> {
        self.0.osmosis_replication_timestamp
    }
}

/// A block of elements with its string table.
pub struct PrimitiveBlock(proto::PrimitiveBlock);

impl PrimitiveBlock {
    /// Every element, group by group: dense nodes, nodes, ways, relations.
    pub fn elements(&self) -> impl Iterator<Item = Element<'_>> {
        let ctx = Ctx {
            strings: self
                .0
                .stringtable
                .as_ref()
                .map_or(&[][..], |t| t.s.as_slice()),
            granularity: i64::from(self.0.granularity.unwrap_or(100)),
            lat_offset: self.0.lat_offset.unwrap_or(0),
            lon_offset: self.0.lon_offset.unwrap_or(0),
        };
        self.0.primitivegroup.iter().flat_map(move |g| {
            let dense = g
                .dense
                .as_ref()
                .map(|d| DenseNodeIter::new(ctx, d))
                .into_iter()
                .flatten()
                .map(Element::DenseNode);
            let nodes = g.nodes.iter().map(move |n| Element::Node(Node { ctx, n }));
            let ways = g.ways.iter().map(move |w| Element::Way(Way { ctx, w }));
            let rels = g
                .relations
                .iter()
                .map(move |r| Element::Relation(Relation { ctx, r }));
            dense.chain(nodes).chain(ways).chain(rels)
        })
    }
}

/// What every element of a block shares: its strings and coordinate scale.
#[derive(Clone, Copy)]
struct Ctx<'a> {
    strings: &'a [Vec<u8>],
    granularity: i64,
    lat_offset: i64,
    lon_offset: i64,
}

impl<'a> Ctx<'a> {
    fn str(&self, index: usize) -> Result<&'a str> {
        let bytes = self
            .strings
            .get(index)
            .ok_or_else(|| anyhow!("PBF string table index {index} is out of bounds"))?;
        std::str::from_utf8(bytes).with_context(|| format!("PBF string table entry {index}"))
    }

    fn tag(&self, key: Option<usize>, val: Option<usize>) -> Option<(&'a str, &'a str)> {
        match (self.str(key?), self.str(val?)) {
            (Ok(k), Ok(v)) => Some((k, v)),
            _ => None,
        }
    }

    fn nano_lat(&self, lat: i64) -> i64 {
        self.lat_offset
            .wrapping_add(self.granularity.wrapping_mul(lat))
    }

    fn nano_lon(&self, lon: i64) -> i64 {
        self.lon_offset
            .wrapping_add(self.granularity.wrapping_mul(lon))
    }
}

/// An element of a block.
pub enum Element<'a> {
    Node(Node<'a>),
    DenseNode(DenseNode<'a>),
    Way(Way<'a>),
    Relation(Relation<'a>),
}

/// The tags of a node, way or relation (parallel key and value indices).
pub struct TagIter<'a> {
    ctx: Ctx<'a>,
    keys: std::slice::Iter<'a, u32>,
    vals: std::slice::Iter<'a, u32>,
}

impl<'a> Iterator for TagIter<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        self.ctx.tag(
            self.keys.next().map(|i| *i as usize),
            self.vals.next().map(|i| *i as usize),
        )
    }
}

/// A node stored on its own.
pub struct Node<'a> {
    ctx: Ctx<'a>,
    n: &'a proto::Node,
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
impl<'a> Node<'a> {
    pub fn id(&self) -> i64 {
        self.n.id
    }

    pub fn tags(&self) -> TagIter<'a> {
        TagIter {
            ctx: self.ctx,
            keys: self.n.keys.iter(),
            vals: self.n.vals.iter(),
        }
    }

    /// Latitude in degrees.
    pub fn lat(&self) -> f64 {
        1e-9 * self.ctx.nano_lat(self.n.lat) as f64
    }

    /// Longitude in degrees.
    pub fn lon(&self) -> f64 {
        1e-9 * self.ctx.nano_lon(self.n.lon) as f64
    }

    /// Latitude in decimicrodegrees (10⁻⁷).
    pub fn decimicro_lat(&self) -> i32 {
        (self.ctx.nano_lat(self.n.lat) / 100) as i32
    }

    /// Longitude in decimicrodegrees (10⁻⁷).
    pub fn decimicro_lon(&self) -> i32 {
        (self.ctx.nano_lon(self.n.lon) / 100) as i32
    }
}

/// A node from a `DenseNodes` group (ids and coordinates already decoded).
pub struct DenseNode<'a> {
    ctx: Ctx<'a>,
    id: i64,
    lat: i64,
    lon: i64,
    keys_vals: &'a [i32],
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
impl<'a> DenseNode<'a> {
    pub fn id(&self) -> i64 {
        self.id
    }

    pub fn tags(&self) -> DenseTagIter<'a> {
        DenseTagIter {
            ctx: self.ctx,
            keys_vals: self.keys_vals.iter(),
        }
    }

    /// Latitude in degrees.
    pub fn lat(&self) -> f64 {
        1e-9 * self.ctx.nano_lat(self.lat) as f64
    }

    /// Longitude in degrees.
    pub fn lon(&self) -> f64 {
        1e-9 * self.ctx.nano_lon(self.lon) as f64
    }

    /// Latitude in decimicrodegrees (10⁻⁷).
    pub fn decimicro_lat(&self) -> i32 {
        (self.ctx.nano_lat(self.lat) / 100) as i32
    }

    /// Longitude in decimicrodegrees (10⁻⁷).
    pub fn decimicro_lon(&self) -> i32 {
        (self.ctx.nano_lon(self.lon) / 100) as i32
    }
}

/// The tags of a dense node (key and value indices, interleaved).
pub struct DenseTagIter<'a> {
    ctx: Ctx<'a>,
    keys_vals: std::slice::Iter<'a, i32>,
}

impl<'a> Iterator for DenseTagIter<'a> {
    type Item = (&'a str, &'a str);

    #[allow(clippy::cast_sign_loss)]
    fn next(&mut self) -> Option<Self::Item> {
        self.ctx.tag(
            self.keys_vals.next().map(|i| *i as usize),
            self.keys_vals.next().map(|i| *i as usize),
        )
    }
}

/// Decodes the columns of a `DenseNodes` group.
struct DenseNodeIter<'a> {
    ctx: Ctx<'a>,
    ids: std::slice::Iter<'a, i64>,
    lats: std::slice::Iter<'a, i64>,
    lons: std::slice::Iter<'a, i64>,
    keys_vals: &'a [i32],
    kv_index: usize,
    id: i64,
    lat: i64,
    lon: i64,
}

impl<'a> DenseNodeIter<'a> {
    fn new(ctx: Ctx<'a>, d: &'a proto::DenseNodes) -> Self {
        Self {
            ctx,
            ids: d.id.iter(),
            lats: d.lat.iter(),
            lons: d.lon.iter(),
            keys_vals: &d.keys_vals,
            kv_index: 0,
            id: 0,
            lat: 0,
            lon: 0,
        }
    }
}

impl<'a> Iterator for DenseNodeIter<'a> {
    type Item = DenseNode<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let (Some(did), Some(dlat), Some(dlon)) =
            (self.ids.next(), self.lats.next(), self.lons.next())
        else {
            return None;
        };
        self.id = self.id.wrapping_add(*did);
        self.lat = self.lat.wrapping_add(*dlat);
        self.lon = self.lon.wrapping_add(*dlon);
        // `(key value)* 0` per node; a missing trailing 0 ends the list.
        let start = self.kv_index;
        let mut end = start;
        for chunk in self.keys_vals[self.kv_index..].chunks(2) {
            if chunk[0] != 0 && chunk.len() == 2 {
                end += 2;
                self.kv_index += 2;
            } else {
                self.kv_index += 1;
                break;
            }
        }
        Some(DenseNode {
            ctx: self.ctx,
            id: self.id,
            lat: self.lat,
            lon: self.lon,
            keys_vals: &self.keys_vals[start..end],
        })
    }
}

/// A way.
pub struct Way<'a> {
    ctx: Ctx<'a>,
    w: &'a proto::Way,
}

impl<'a> Way<'a> {
    pub fn id(&self) -> i64 {
        self.w.id
    }

    pub fn tags(&self) -> TagIter<'a> {
        TagIter {
            ctx: self.ctx,
            keys: self.w.keys.iter(),
            vals: self.w.vals.iter(),
        }
    }

    /// The node ids, in order.
    pub fn refs(&self) -> impl Iterator<Item = i64> + 'a {
        self.w.refs.iter().scan(0i64, |id, d| {
            *id = id.wrapping_add(*d);
            Some(*id)
        })
    }
}

/// The element type of a relation member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelMemberType {
    Node,
    Way,
    Relation,
    /// A member type this format version does not define.
    Unknown(i32),
}

/// A member of a relation.
pub struct RelMember<'a> {
    ctx: Ctx<'a>,
    role_sid: i32,
    pub member_id: i64,
    pub member_type: RelMemberType,
}

impl<'a> RelMember<'a> {
    /// The member's role (an error if the string table cannot give it).
    #[allow(clippy::cast_sign_loss)]
    pub fn role(&self) -> Result<&'a str> {
        self.ctx.str(self.role_sid as usize)
    }
}

/// A relation.
pub struct Relation<'a> {
    ctx: Ctx<'a>,
    r: &'a proto::Relation,
}

impl<'a> Relation<'a> {
    pub fn id(&self) -> i64 {
        self.r.id
    }

    pub fn tags(&self) -> TagIter<'a> {
        TagIter {
            ctx: self.ctx,
            keys: self.r.keys.iter(),
            vals: self.r.vals.iter(),
        }
    }

    /// The members, in order.
    pub fn members(&self) -> impl Iterator<Item = RelMember<'a>> + 'a {
        let ctx = self.ctx;
        self.r
            .roles_sid
            .iter()
            .zip(&self.r.memids)
            .zip(&self.r.types)
            .scan(0i64, move |id, ((role, did), t)| {
                *id = id.wrapping_add(*did);
                Some(RelMember {
                    ctx,
                    role_sid: *role,
                    member_id: *id,
                    member_type: match t {
                        0 => RelMemberType::Node,
                        1 => RelMemberType::Way,
                        2 => RelMemberType::Relation,
                        other => RelMemberType::Unknown(*other),
                    },
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    use super::*;

    fn frame(out: &mut Vec<u8>, kind: &str, blob: &proto::Blob) {
        let data = blob.encode_to_vec();
        let header = proto::BlobHeader {
            r#type: kind.to_owned(),
            datasize: i32::try_from(data.len()).expect("size"),
        }
        .encode_to_vec();
        out.extend_from_slice(&u32::try_from(header.len()).expect("len").to_be_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(&data);
    }

    fn zlib(bytes: &[u8]) -> Vec<u8> {
        let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
        e.write_all(bytes).expect("deflate");
        e.finish().expect("deflate")
    }

    fn strings(s: &[&[u8]]) -> proto::StringTable {
        proto::StringTable {
            s: s.iter().map(|x| x.to_vec()).collect(),
        }
    }

    /// A header blob (raw) and one data block (zlib) with every element kind.
    fn sample() -> Vec<u8> {
        let mut file = Vec::new();
        let header = proto::HeaderBlock {
            osmosis_replication_timestamp: Some(1_766_188_800),
        };
        frame(
            &mut file,
            "OSMHeader",
            &proto::Blob {
                raw: Some(header.encode_to_vec()),
                ..Default::default()
            },
        );
        // 0 "", 1 amenity, 2 school, 3 name, 4 Royal, 5 outer, 6 type,
        // 7 multipolygon, 8 not UTF-8, 9 highway, 10 primary
        let table = strings(&[
            b"",
            b"amenity",
            b"school",
            b"name",
            b"Royal",
            b"outer",
            b"type",
            b"multipolygon",
            b"\xff\xfe",
            b"highway",
            b"primary",
        ]);
        let block = proto::PrimitiveBlock {
            stringtable: Some(table),
            primitivegroup: vec![
                proto::PrimitiveGroup {
                    dense: Some(proto::DenseNodes {
                        id: vec![10, 1, 5],
                        lat: vec![69_000_000, 10, -20],
                        lon: vec![799_000_000, -5, 7],
                        // node 10: amenity=school name=Royal; node 11: none;
                        // node 16: a key that is not UTF-8, then highway=primary
                        keys_vals: vec![1, 2, 3, 4, 0, 0, 8, 2, 9, 10, 0],
                    }),
                    nodes: vec![proto::Node {
                        id: 7,
                        keys: vec![9],
                        vals: vec![10],
                        lat: 70_000_000,
                        lon: -800_000_000,
                    }],
                    ..Default::default()
                },
                proto::PrimitiveGroup {
                    ways: vec![proto::Way {
                        id: 100,
                        keys: vec![9],
                        vals: vec![10],
                        refs: vec![10, 1, 5, -16],
                    }],
                    relations: vec![proto::Relation {
                        id: 500,
                        keys: vec![6],
                        vals: vec![7],
                        roles_sid: vec![5, 0, 99],
                        memids: vec![100, -93, 100],
                        types: vec![1, 0, 2],
                    }],
                    ..Default::default()
                },
            ],
            granularity: None,
            lat_offset: Some(1_000),
            lon_offset: None,
        };
        frame(
            &mut file,
            "OSMData",
            &proto::Blob {
                raw_size: Some(i32::try_from(block.encoded_len()).expect("size")),
                zlib_data: Some(zlib(&block.encode_to_vec())),
                ..Default::default()
            },
        );
        frame(
            &mut file,
            "SomethingElse",
            &proto::Blob {
                raw: Some(Vec::new()),
                ..Default::default()
            },
        );
        file
    }

    #[test]
    fn reads_every_element_kind() {
        let blobs: Vec<Blob> = BlobReader::new(sample().as_slice())
            .collect::<Result<_>>()
            .expect("blobs");
        assert_eq!(blobs.len(), 3);
        let BlobDecode::OsmHeader(h) = blobs[0].decode().expect("header") else {
            panic!("not a header")
        };
        assert_eq!(h.osmosis_replication_timestamp(), Some(1_766_188_800));
        assert!(matches!(
            blobs[2].decode().expect("unknown"),
            BlobDecode::Unknown(k) if k == "SomethingElse"
        ));
        let BlobDecode::OsmData(block) = blobs[1].decode().expect("data") else {
            panic!("not data")
        };
        let mut seen = Vec::new();
        for el in block.elements() {
            match el {
                Element::DenseNode(n) => seen.push(format!(
                    "dense {} {} {} {:?} {:?}",
                    n.id(),
                    n.decimicro_lat(),
                    n.decimicro_lon(),
                    [n.lat(), n.lon()],
                    n.tags().collect::<Vec<_>>()
                )),
                Element::Node(n) => seen.push(format!(
                    "node {} {} {} {:?} {:?}",
                    n.id(),
                    n.decimicro_lat(),
                    n.decimicro_lon(),
                    [n.lat(), n.lon()],
                    n.tags().collect::<Vec<_>>()
                )),
                Element::Way(w) => seen.push(format!(
                    "way {} {:?} {:?}",
                    w.id(),
                    w.refs().collect::<Vec<_>>(),
                    w.tags().collect::<Vec<_>>()
                )),
                Element::Relation(r) => seen.push(format!(
                    "relation {} {:?} {:?}",
                    r.id(),
                    r.members()
                        .map(|m| (m.member_type, m.member_id, m.role().ok()))
                        .collect::<Vec<_>>(),
                    r.tags().collect::<Vec<_>>()
                )),
            }
        }
        assert_eq!(
            seen,
            [
                // lat = 1000 + 100 * 69_000_000 nanodegrees = 69_000_010 decimicro
                r#"dense 10 69000010 799000000 [6.9000010000000005, 79.9] [("amenity", "school"), ("name", "Royal")]"#,
                r#"dense 11 69000020 798999995 [6.900002000000001, 79.8999995] []"#,
                // its first key is not UTF-8: no tags, as osmpbf read it
                r#"dense 16 69000000 799000002 [6.9, 79.90000020000001] []"#,
                r#"node 7 70000010 -800000000 [7.000001, -80.0] [("highway", "primary")]"#,
                r#"way 100 [10, 11, 16, 0] [("highway", "primary")]"#,
                r#"relation 500 [(Way, 100, Some("outer")), (Node, 7, Some("")), (Relation, 107, None)] [("type", "multipolygon")]"#,
            ]
        );
    }

    #[test]
    fn ends_at_the_end_of_the_file_and_stops_after_an_error() {
        assert_eq!(BlobReader::new(&[][..]).count(), 0);
        let mut file = sample();
        file.truncate(file.len() - 3);
        let r: Vec<Result<Blob>> = BlobReader::new(file.as_slice()).collect();
        assert_eq!(r.len(), 3);
        assert!(r[2].is_err());
        let mut big = Vec::new();
        big.extend_from_slice(
            &u32::try_from(MAX_BLOB_HEADER_SIZE)
                .expect("n")
                .to_be_bytes(),
        );
        let r: Vec<Result<Blob>> = BlobReader::new(big.as_slice()).collect();
        assert_eq!(r.len(), 1);
        assert!(r[0].is_err());
    }

    #[test]
    fn oversized_blobs_and_a_cut_size_are_errors() {
        // a size past the blob limit is refused before the blob is read
        let header = proto::BlobHeader {
            r#type: "OSMData".to_owned(),
            datasize: i32::try_from(MAX_BLOB_MESSAGE_SIZE).expect("n"),
        }
        .encode_to_vec();
        let mut file = u32::try_from(header.len())
            .expect("len")
            .to_be_bytes()
            .to_vec();
        file.extend_from_slice(&header);
        let err = BlobReader::new(file.as_slice())
            .next()
            .expect("one")
            .err()
            .expect("too big");
        assert!(err.to_string().contains("too big"), "{err}");
        // a blob that inflates past the limit is an error, not a cut message
        let mut file = Vec::new();
        frame(
            &mut file,
            "OSMData",
            &proto::Blob {
                zlib_data: Some(zlib(&vec![0; 32 * 1024 * 1024 + 1])),
                ..Default::default()
            },
        );
        let blob = BlobReader::new(file.as_slice())
            .next()
            .expect("one")
            .expect("blob");
        let err = blob.decode().err().expect("inflates past");
        assert!(err.to_string().contains("inflates past"), "{err}");
        // a file cut inside the size of the next blob is truncated
        let mut file = sample();
        file.extend_from_slice(&[0, 0]);
        let r: Vec<Result<Blob>> = BlobReader::new(file.as_slice()).collect();
        assert_eq!(r.len(), 4);
        assert!(r[3].is_err());
    }

    #[test]
    fn overflowing_deltas_wrap_without_a_panic() {
        let block = PrimitiveBlock(proto::PrimitiveBlock {
            stringtable: Some(strings(&[b""])),
            primitivegroup: vec![proto::PrimitiveGroup {
                dense: Some(proto::DenseNodes {
                    id: vec![i64::MAX, 1],
                    lat: vec![i64::MAX, 1],
                    lon: vec![i64::MIN, -1],
                    keys_vals: Vec::new(),
                }),
                ways: vec![proto::Way {
                    id: 1,
                    refs: vec![i64::MAX, 1],
                    ..Default::default()
                }],
                relations: vec![proto::Relation {
                    id: 2,
                    roles_sid: vec![0, 0],
                    memids: vec![i64::MIN, -1],
                    types: vec![1, 9],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            granularity: Some(i32::MAX),
            lat_offset: Some(i64::MAX),
            lon_offset: Some(i64::MIN),
        });
        let mut ids = Vec::new();
        for el in block.elements() {
            match el {
                Element::DenseNode(n) => {
                    let _ = (n.lat(), n.lon(), n.decimicro_lat(), n.decimicro_lon());
                    ids.push(n.id());
                }
                Element::Way(w) => ids.extend(w.refs()),
                Element::Relation(r) => ids.extend(r.members().map(|m| m.member_id)),
                Element::Node(_) => {}
            }
        }
        assert_eq!(
            ids,
            [i64::MAX, i64::MIN, i64::MAX, i64::MIN, i64::MIN, i64::MAX]
        );
    }

    #[test]
    fn a_blob_without_raw_or_zlib_data_is_an_error() {
        let mut file = Vec::new();
        frame(&mut file, "OSMData", &proto::Blob::default());
        let blob = BlobReader::new(file.as_slice())
            .next()
            .expect("one")
            .expect("blob");
        assert!(blob.decode().is_err());
    }
}
