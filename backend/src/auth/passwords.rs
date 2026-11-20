//! Password hashing using Argon2id (PHC string format).

use argon2::{Algorithm, Argon2, Params, Version};
use password_hash::phc::PasswordHash;
use password_hash::{CustomizedPasswordHasher, PasswordVerifier};
use rand::RngCore;

const M_COST: u32 = 19_456;
const T_COST: u32 = 2;
const P_COST: u32 = 1;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;

pub fn hash_password(password: &str) -> crate::error::ApiResult<String> {
    let mut salt = [0u8; SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);

    let params = Params::new(M_COST, T_COST, P_COST, Some(HASH_LEN))
        .map_err(|e| crate::error::ApiError::Other(format!("argon2 params: {e}")))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params.clone());

    let hash = argon
        .hash_password_customized(
            password.as_bytes(),
            &salt,
            None,
            None,
            params.clone(),
        )
        .map_err(|e| crate::error::ApiError::Other(format!("argon2 hash: {e}")))?;

    Ok(hash.to_string())
}

pub fn verify_password(password: &str, encoded: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(encoded) else {
        return false;
    };
    Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok()
}
