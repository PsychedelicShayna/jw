use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
use xxhash_rust::xxh3::{xxh3_128, Xxh3Default};

#[derive(Debug, Clone)]
pub enum HashAlgorithm {
    Xxh3,
    Blake3,
    #[cfg(feature = "eval")]
    Xxh32,
    #[cfg(feature = "eval")]
    Hybrid,
    #[cfg(feature = "eval")]
    HybridReverse,
    #[cfg(feature = "eval")]
    Hybrid3,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Md5,
}

impl HashAlgorithm {
    pub fn digest_size(&self) -> usize {
        match self {
            Self::Xxh3 => 16,
            Self::Blake3 => 32,
            #[cfg(feature = "eval")]
            Self::Xxh32 => 4,
            #[cfg(feature = "eval")]
            Self::Hybrid | Self::HybridReverse | Self::Hybrid3 => 33,
            Self::Sha224 => 28,
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
            Self::Md5 => 16,
        }
    }
}

impl From<&String> for HashAlgorithm {
    fn from(s: &String) -> Self {
        match s.to_lowercase().as_str() {
            "xxh3" => Self::Xxh3,
            "blake3" => Self::Blake3,
            #[cfg(feature = "eval")]
            "xxh32" => Self::Xxh32,
            #[cfg(feature = "eval")]
            "hybrid" => Self::Hybrid,
            #[cfg(feature = "eval")]
            "hybrid-reverse" => Self::HybridReverse,
            #[cfg(feature = "eval")]
            "hybrid3" => Self::Hybrid3,
            "sha224" => Self::Sha224,
            "sha256" => Self::Sha256,
            "sha384" => Self::Sha384,
            "sha512" => Self::Sha512,
            "md5" => Self::Md5,
            _ => panic!("Invalid hash algorithm! '{}'", s),
        }
    }
}

const CHUNK_SIZE: usize = 128 * 1024;
const BLAKE3_CHUNK_SIZE: usize = 1024 * 1024;

thread_local! {
    static BUFFER: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

pub fn hash_file(algorithm: &HashAlgorithm, path: &Path) -> io::Result<String> {
    let mapped_threshold = match algorithm {
        HashAlgorithm::Blake3 => Some(BLAKE3_CHUNK_SIZE as u64),
        #[cfg(feature = "eval")]
        HashAlgorithm::Hybrid => Some(BLAKE3_CHUNK_SIZE as u64),
        #[cfg(feature = "eval")]
        HashAlgorithm::Hybrid3 => Some(64 * 1024 * 1024),
        _ => None,
    };
    if let Some(limit) = mapped_threshold {
        if path.metadata()?.len() >= limit {
            let digest = blake3::Hasher::new().update_mmap_rayon(path)?.finalize();
            #[cfg(feature = "eval")]
            if !matches!(algorithm, HashAlgorithm::Blake3) {
                return Ok(format!("03{}", digest.to_hex()));
            }
            return Ok(hex(digest.as_bytes()));
        }
    }
    let mut file = File::open(path)?;
    BUFFER.with(|slot| {
        // Rayon may run another file hash on this worker during update_rayon.
        // Take ownership instead of holding a thread-local borrow across it.
        let mut buffer = slot.take();
        let size = match algorithm {
            HashAlgorithm::Blake3 => BLAKE3_CHUNK_SIZE,
            #[cfg(feature = "eval")]
            HashAlgorithm::Hybrid | HashAlgorithm::HybridReverse | HashAlgorithm::Hybrid3 => {
                BLAKE3_CHUNK_SIZE
            }
            _ => CHUNK_SIZE,
        };
        if buffer.len() < size {
            buffer.resize(size, 0);
        }
        let result = hash_open_file(algorithm, &mut file, &mut buffer[..size]);
        slot.set(buffer);
        result
    })
}

fn hash_open_file(
    algorithm: &HashAlgorithm,
    file: &mut File,
    buffer: &mut [u8],
) -> io::Result<String> {
    let first = read_chunk(file, buffer)?;
    // Only query metadata after filling the buffer: most files need no stat.
    if first == buffer.len()
        && matches!(algorithm, HashAlgorithm::Xxh3)
        && file.metadata()?.len() >= 128 * 1024 * 1024
    {
        // As with BLAKE3's mapped path, input files must remain stable during
        // indexing. Use the opened descriptor rather than looking up the path again.
        let map = unsafe { memmap2::Mmap::map(&*file)? };
        return Ok(hex(&xxh3_128(&map).to_ne_bytes()));
    }
    finish_hash(algorithm, file, buffer, first)
}

#[cfg(test)]
fn hash_reader(
    algorithm: &HashAlgorithm,
    reader: &mut impl Read,
    buffer: &mut [u8],
) -> io::Result<String> {
    let first = read_chunk(reader, buffer)?;
    finish_hash(algorithm, reader, buffer, first)
}

fn finish_hash(
    algorithm: &HashAlgorithm,
    reader: &mut impl Read,
    buffer: &mut [u8],
    first: usize,
) -> io::Result<String> {
    // Decide from bytes already read, never from discovery order or worker load.
    #[cfg(feature = "eval")]
    let selected = match algorithm {
        HashAlgorithm::Hybrid if first < CHUNK_SIZE => &HashAlgorithm::Xxh32,
        HashAlgorithm::Hybrid3 if first >= CHUNK_SIZE => &HashAlgorithm::Xxh3,
        HashAlgorithm::HybridReverse if first >= CHUNK_SIZE => &HashAlgorithm::Xxh32,
        HashAlgorithm::Hybrid | HashAlgorithm::HybridReverse | HashAlgorithm::Hybrid3 => {
            &HashAlgorithm::Blake3
        }
        _ => algorithm,
    };
    #[cfg(not(feature = "eval"))]
    let selected = algorithm;
    let input = &buffer[..first];
    let digest = match selected {
        #[cfg(feature = "eval")]
        HashAlgorithm::Hybrid | HashAlgorithm::HybridReverse | HashAlgorithm::Hybrid3 => {
            unreachable!()
        }
        #[cfg(feature = "eval")]
        HashAlgorithm::Xxh32 => {
            use xxhash_rust::xxh32::{xxh32, Xxh32};
            let value = if first < buffer.len() {
                xxh32(input, 0)
            } else {
                let mut state = Xxh32::new(0);
                feed(reader, buffer, first, |chunk| state.update(chunk))?;
                state.digest()
            };
            hex(&value.to_be_bytes())
        }
        // jw manifests store the native-endian bytes, not the numeric hex value.
        HashAlgorithm::Xxh3 if first < buffer.len() => hex(&xxh3_128(input).to_ne_bytes()),
        HashAlgorithm::Xxh3 => {
            let mut hasher = Xxh3Default::default();
            feed(reader, buffer, first, |chunk| hasher.update(chunk))?;
            hex(&hasher.digest128().to_ne_bytes())
        }
        HashAlgorithm::Blake3 if first < CHUNK_SIZE && first < buffer.len() => {
            hex(blake3::hash(input).as_bytes())
        }
        HashAlgorithm::Blake3 => {
            let mut hasher = blake3::Hasher::new();
            feed(reader, buffer, first, |chunk| {
                // BLAKE3 recommends serial updates below 128 KiB on x86_64.
                if chunk.len() >= CHUNK_SIZE {
                    hasher.update_rayon(chunk);
                } else {
                    hasher.update(chunk);
                }
            })?;
            hex(hasher.finalize().as_bytes())
        }
        HashAlgorithm::Sha224 => sha::<Sha224>(reader, buffer, first)?,
        HashAlgorithm::Sha256 => sha::<Sha256>(reader, buffer, first)?,
        HashAlgorithm::Sha384 => sha::<Sha384>(reader, buffer, first)?,
        HashAlgorithm::Sha512 => sha::<Sha512>(reader, buffer, first)?,
        HashAlgorithm::Md5 => {
            let mut hasher = md5::Context::new();
            feed(reader, buffer, first, |chunk| hasher.consume(chunk))?;
            hex(&hasher.compute().0)
        }
    };
    #[cfg(feature = "eval")]
    if matches!(
        algorithm,
        HashAlgorithm::Hybrid | HashAlgorithm::HybridReverse | HashAlgorithm::Hybrid3
    ) {
        let tag = match selected {
            HashAlgorithm::Xxh32 => "01",
            HashAlgorithm::Xxh3 => "02",
            _ => "03",
        };
        return Ok(format!("{tag}{digest:0<64}"));
    }
    Ok(digest)
}

fn sha<D: Digest>(reader: &mut impl Read, buffer: &mut [u8], first: usize) -> io::Result<String> {
    let mut hasher = D::new();
    feed(reader, buffer, first, |chunk| hasher.update(chunk))?;
    Ok(hex(&hasher.finalize()))
}

fn feed(
    reader: &mut impl Read,
    buffer: &mut [u8],
    mut len: usize,
    mut update: impl FnMut(&[u8]),
) -> io::Result<()> {
    while len != 0 {
        update(&buffer[..len]);
        if len < buffer.len() {
            break;
        }
        len = read_chunk(reader, buffer)?;
    }
    Ok(())
}

// Only EOF, not a short read, means the buffer contains the last chunk.
fn read_chunk(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut len = 0;
    while len < buffer.len() {
        match reader.read(&mut buffer[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(len)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 15) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FailOnce(Option<io::ErrorKind>);

    impl Read for FailOnce {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            match self.0.take() {
                Some(kind) => Err(kind.into()),
                None => Ok(0),
            }
        }
    }

    #[test]
    fn short_reads_and_interruptions_do_not_truncate_hashes() {
        let mut reader = b"a"
            .as_slice()
            .chain(FailOnce(Some(io::ErrorKind::Interrupted)))
            .chain(b"bc".as_slice());
        let hash = hash_reader(&HashAlgorithm::Md5, &mut reader, &mut [0; 8]).unwrap();
        assert_eq!(hash, "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn errors_after_a_full_chunk_abort_the_hash() {
        let mut reader = b"abc"
            .as_slice()
            .chain(FailOnce(Some(io::ErrorKind::PermissionDenied)));
        let err = hash_reader(&HashAlgorithm::Xxh3, &mut reader, &mut [0; 3]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn blake3_parallel_chunks_and_serial_tails_match_one_shot_hashes() {
        let chunk = BLAKE3_CHUNK_SIZE;
        let mut input = vec![0; 2 * chunk + 17];
        for (i, block) in input.chunks_mut(4093).enumerate() {
            block[0] = i as u8;
        }
        let mut buffer = vec![0; chunk];
        for len in [0, chunk - 1, chunk, chunk + 1, input.len()] {
            let mut bytes = &input[..len];
            let expected = blake3::hash(bytes).to_hex();
            let hash = hash_reader(&HashAlgorithm::Blake3, &mut bytes, &mut buffer).unwrap();
            assert_eq!(hash, expected.as_str());
        }
    }

    #[test]
    fn xxh3_preserves_native_byte_order_across_the_streaming_boundary() {
        let input = vec![0xa5; CHUNK_SIZE + 1];
        let mut buffer = vec![0; CHUNK_SIZE];
        for len in [CHUNK_SIZE - 1, CHUNK_SIZE, CHUNK_SIZE + 1] {
            let mut bytes = &input[..len];
            let expected = hex(&xxh3_128(bytes).to_ne_bytes());
            let hash = hash_reader(&HashAlgorithm::Xxh3, &mut bytes, &mut buffer).unwrap();
            assert_eq!(hash, expected);
        }
    }
}
