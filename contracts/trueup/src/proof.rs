//! Record lists are Merkle trees of SHA-256 hashes; see `docs/SPEC.md`.
use soroban_sdk::{xdr::ToXdr, Bytes, BytesN, Env, MuxedAddress, Vec};

const LEAF: u8 = 0;
const NODE: u8 = 1;

pub fn leaf(env: &Env, holder: &MuxedAddress, shares: i128) -> BytesN<32> {
    let mut data = Bytes::from_array(env, &[LEAF]);
    data.append(&holder.address().to_xdr(env));
    data.push_back(holder.id().is_some() as u8);
    data.extend_from_array(&holder.id().unwrap_or(0).to_be_bytes());
    data.extend_from_array(&shares.to_be_bytes());
    env.crypto().sha256(&data).to_bytes()
}

pub fn verify(env: &Env, root: &BytesN<32>, leaf: BytesN<32>, proof: &Vec<BytesN<32>>) -> bool {
    let mut hash = leaf;
    for other in proof.iter() {
        let (low, high) = if hash < other { (hash, other) } else { (other, hash) };
        let mut data = Bytes::from_array(env, &[NODE]);
        data.append(low.as_ref());
        data.append(high.as_ref());
        hash = env.crypto().sha256(&data).to_bytes();
    }
    hash == *root
}
