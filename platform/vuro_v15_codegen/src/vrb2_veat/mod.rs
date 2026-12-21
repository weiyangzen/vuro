// SPDX-License-Identifier: Apache-2.0
//! Reconciled Multi-ISA `112B VRB2` + `148B` 32-Cap `VEAT` Binary Packer & Pooled `zbus` Hostcall ABI (`VUR-Z-007`).

pub mod crypto;
pub mod envelope;
pub mod hostcall;

pub use crypto::{ct_eq, ed25519_public_key, ed25519_sign, ed25519_verify, format_sri_sha384, sha256, sha384_slices};
pub use envelope::{
    pack_reconciled_vrb2, unpack_and_verify_reconciled_vrb2, PackSpec, TargetIsa, VeatRecord,
    VerifiedVrb2Veat, Vrb2Header112, Vrb2VeatError, ED25519_PUBKEY_LEN, ED25519_SIG_LEN,
    VEAT_FIXED_LEN, VEAT_MAGIC, VEAT_MIN_TRAILER_LEN_148, VRB2_HEADER_LEN_112, VRB2_MAGIC,
    VRB2_SIGNING_DOMAIN, VRB2_VERSION, VRB_FLAG_CAPABILITY_SIGNED, VRB_FLAG_HAS_DWARF,
    VRB_FLAG_HAS_SOURCEMAP, VRB_FLAG_ZCAP32_EXT, ZCAP32_VALID_MASK, ZCAP_ALLOC, ZCAP_AUDIO,
    ZCAP_CAMERA, ZCAP_CLOCK, ZCAP_GPU_SPIRV, ZCAP_IO, ZCAP_NET, ZCAP_UI_VUROSOA2, ZCAP_ZBUS_MEMFD,
    ZCAP_ZBUS_RECV, ZCAP_ZBUS_SEND,
};
pub use hostcall::{
    HostcallError, PooledSandboxInstance, TierS2HostPool, ZBusHostcallOp, ZBusRingDesc64,
    TIER_S2_MAX_MEMORY_BYTES, TIER_S2_MIN_MEMORY_BYTES, ZBUS_SLOT_ALIGN,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_elf(e_machine: u16) -> Vec<u8> {
        let mut b = vec![0u8; 64];
        b[0..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[18..20].copy_from_slice(&e_machine.to_le_bytes());
        b
    }

    #[test]
    fn exact_112b_vrb2_and_148b_32cap_veat_multi_isa_roundtrip() {
        let seed = [0x42u8; 32];
        let pk = ed25519_public_key(&seed);
        let zcap32: u32 = (ZCAP_ALLOC | ZCAP_ZBUS_SEND | ZCAP_ZBUS_RECV | ZCAP_UI_VUROSOA2 | ZCAP_GPU_SPIRV) as u32;

        let wasm_payload = b"\0asm\x01\x00\x00\x00\x01\x04\x01\x60\x00\x00";
        let arm64_payload = fake_elf(183);
        let x64_payload = fake_elf(62);
        let rv64_payload = fake_elf(243);
        let vhir_payload = b"VHIR\x01\x06\x00\x00";

        let cases: [(TargetIsa, &[u8]); 5] = [
            (TargetIsa::Wasm32MvpSimd, wasm_payload),
            (TargetIsa::NativeAotArm64, &arm64_payload),
            (TargetIsa::NativeAotX86_64, &x64_payload),
            (TargetIsa::NativeAotRiscv64, &rv64_payload),
            (TargetIsa::VuroHirBc, vhir_payload),
        ];

        for (isa, payload) in cases {
            let env = pack_reconciled_vrb2(&PackSpec {
                target_isa: isa,
                zcap_mask: zcap32,
                payload,
                metadata: b"{\"pkg\":\"zroid.demo\"}",
                sourcemap: b"",
                has_dwarf: false,
                canonical_veat_text: "",
                ed25519_seed: Some(&seed),
            })
            .expect("pack");

            assert_eq!(VRB2_HEADER_LEN_112, 112);
            assert_eq!(VEAT_MIN_TRAILER_LEN_148, 148);
            assert_eq!(env.len(), 112 + payload.len() + 20 + 148);

            let ver = unpack_and_verify_reconciled_vrb2(&env, Some(&pk)).expect("verify");
            assert_eq!(ver.header.target_isa, isa);
            assert_eq!(ver.header.effect_mask, zcap32 as u64);
            assert_eq!(ver.trailer_len, 148);
            assert!(ver.sri_string.starts_with("sha384-"));
            assert_eq!(ver.sri_string.len(), 71);
            assert_eq!(ver.signer_pubkey, Some(pk));

            // 1-bit tamper in payload -> SRI SHA-384 fails closed
            let mut bad_p = env.clone();
            bad_p[112 + payload.len() - 1] ^= 0x01;
            assert_eq!(
                unpack_and_verify_reconciled_vrb2(&bad_p, Some(&pk)).unwrap_err(),
                Vrb2VeatError::SriSha384Mismatch
            );

            // 1-bit tamper in signature -> Ed25519 fails closed
            let mut bad_s = env.clone();
            let last = bad_s.len() - 1;
            bad_s[last] ^= 0x80;
            assert_eq!(
                unpack_and_verify_reconciled_vrb2(&bad_s, Some(&pk)).unwrap_err(),
                Vrb2VeatError::InvalidEd25519Signature
            );

            // Trailing byte rejected fail-closed
            let mut trailing = env.clone();
            trailing.push(0x00);
            assert!(matches!(
                unpack_and_verify_reconciled_vrb2(&trailing, Some(&pk)),
                Err(Vrb2VeatError::TrailingBytes(1))
            ));
        }

        // Retired VMOD magic rejected
        assert_eq!(
            unpack_and_verify_reconciled_vrb2(b"VMOD\x00\x00\x00\x00", None).unwrap_err(),
            Vrb2VeatError::LegacyVmodRetired
        );
    }

    #[test]
    fn pooled_4_to_256_mib_zbus_hostcalls_and_capability_traps() {
        assert_eq!(std::mem::size_of::<ZBusRingDesc64>(), 64);
        assert_eq!(std::mem::align_of::<ZBusRingDesc64>(), 64);

        let mut pool = TierS2HostPool::new(512 * 1024 * 1024);
        // Reject < 4 MiB and > 256 MiB
        assert!(matches!(
            pool.spawn(2 * 1024 * 1024, ZCAP_ZBUS_SEND, 1000, 16),
            Err(HostcallError::MemoryOutOfRange { .. })
        ));
        assert!(matches!(
            pool.spawn(512 * 1024 * 1024, ZCAP_ZBUS_SEND, 1000, 16),
            Err(HostcallError::MemoryOutOfRange { .. })
        ));

        // Spawn 64 MiB instance (proves Blocker V8 4 MiB cap lifted!)
        let mut inst = pool
            .spawn(64 * 1024 * 1024, ZCAP_ZBUS_SEND | ZCAP_UI_VUROSOA2 | ZCAP_CLOCK, 150, 4)
            .expect("spawn 64MiB Tier-S2");
        assert_eq!(pool.reserved_bytes(), 64 * 1024 * 1024);

        let desc = ZBusRingDesc64 {
            channel_id: 7,
            msg_type: 1,
            shm_offset: 256,
            payload_len: 1024,
            fd_slot: -1,
            generation: 1,
            reserved: [0; 4],
        };
        inst.hostcall_zbus_send(desc).expect("zbus send");
        assert_eq!(inst.hostcall_vurosoa2_commit(4096, 8192).unwrap(), 1);
        assert!(inst.hostcall_clock_ns().unwrap() > 0);

        // Missing ZCAP_ZBUS_RECV fails closed
        assert!(matches!(
            inst.hostcall_zbus_recv(),
            Err(HostcallError::CapabilityDenied { op: ZBusHostcallOp::ZbusRecv, .. })
        ));

        // Misaligned shm_offset rejected
        let mut bad_desc = desc;
        bad_desc.shm_offset = 12;
        assert!(matches!(
            inst.hostcall_zbus_send(bad_desc),
            Err(HostcallError::InvalidAlignment { offset: 12 })
        ));

        // Exhaust remaining fuel (150 - 25 - 60 - 5 = 60 -> 1 commit leaves 0, next fails OutOfFuel)
        assert_eq!(inst.hostcall_vurosoa2_commit(4096, 8192).unwrap(), 2);
        assert!(matches!(
            inst.hostcall_vurosoa2_commit(4096, 8192),
            Err(HostcallError::OutOfFuel { .. })
        ));

        pool.release(inst);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
