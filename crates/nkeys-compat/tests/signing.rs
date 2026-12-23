use nkeys::{KeyPair, KeyPairType};

// NATS user key for the all-zero test seed. The signature over "company-os"
// was calculated independently with Node's Ed25519 implementation.
const PUBLIC: &str = "UA5WUJ54Z23KILLCUOUNAKTPBVZWKMQVO4O6EQ5GHLAERIMLLHNCTYM5";
const MESSAGE: &[u8] = b"company-os";
const SIGNATURE: [u8; 64] = [
    236, 126, 232, 15, 102, 137, 55, 71, 20, 1, 66, 218, 26, 248, 157, 103, 104, 72, 99, 8, 138, 6,
    233, 107, 102, 201, 214, 213, 214, 254, 38, 12, 18, 31, 169, 212, 163, 165, 28, 152, 88, 59,
    207, 19, 55, 81, 65, 244, 149, 8, 209, 143, 14, 106, 39, 27, 117, 121, 35, 17, 214, 143, 204,
    14,
];

#[test]
fn restored_user_seed_preserves_identity_and_signature() {
    let user = KeyPair::new_from_raw(KeyPairType::User, [0; 32]).unwrap();
    let restored = KeyPair::from_seed(&user.seed().unwrap()).unwrap();
    assert_eq!(restored.key_pair_type(), KeyPairType::User);
    assert_eq!(restored.public_key(), PUBLIC);
    assert_eq!(restored.sign(MESSAGE).unwrap(), SIGNATURE);
}

#[test]
fn public_key_verifies_only_the_original_message() {
    let verifier = KeyPair::from_public_key(PUBLIC).unwrap();
    verifier.verify(MESSAGE, &SIGNATURE).unwrap();
    assert!(verifier.verify(b"other-company", &SIGNATURE).is_err());
}
