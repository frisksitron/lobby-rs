//! The updater against a release feed on loopback: a newer release downloads with progress, is
//! checked against its manifest and swaps in; a corrupt one is thrown away; the current one is
//! never downloaded.

use std::{fs, time::Duration};

use lobby_client::{
    MemoryTokenStore,
    testing::{FakeReleases, test_client},
    update::{
        ASSET, Check, Manifest, ReleaseFeed, UpdateError, UpdateStatus, UpdateTiming, Version,
        sha256_hex, swap_in, trusted_comment,
    },
};
use tokio::sync::watch;

use crate::common::WAIT;

const CURRENT: Version = Version {
    major: 0,
    minor: 9,
    patch: 4,
};
const NEWER: Version = Version {
    major: 0,
    minor: 10,
    patch: 0,
};

fn timing() -> UpdateTiming {
    UpdateTiming {
        first_check: Duration::ZERO,
        check_every: Duration::from_secs(24 * 60 * 60),
    }
}

/// An app big enough to arrive in many chunks.
fn app() -> Vec<u8> {
    (0..600_000u32).map(|i| (i % 251) as u8).collect()
}

async fn until(
    status: &mut watch::Receiver<UpdateStatus>,
    done: impl Fn(&UpdateStatus) -> bool,
) -> UpdateStatus {
    tokio::time::timeout(WAIT, async {
        loop {
            let now = status.borrow_and_update().clone();
            if done(&now) {
                return now;
            }
            status.changed().await.expect("the updater runs");
        }
    })
    .await
    .expect("the updater settles")
}

#[tokio::test]
async fn a_newer_release_downloads_with_progress_and_swaps_in() {
    let asset = app();
    let manifest = Manifest {
        version: NEWER,
        size: asset.len() as u64,
        sha256: sha256_hex(&asset),
        signature: None,
    };
    let releases = FakeReleases::holding_halfway(manifest, asset.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let client = test_client(&MemoryTokenStore::new());
    let updater = client.updater(releases.feed(), CURRENT, dir.path().to_owned(), timing());
    let mut status = updater.status();

    until(&mut status, |s| {
        matches!(s, UpdateStatus::Downloading { received, total, .. }
            if *received > 0 && received < total)
    })
    .await;
    releases.let_rest_through();
    let ready = until(&mut status, |s| matches!(s, UpdateStatus::Ready { .. })).await;
    let UpdateStatus::Ready { version, file } = ready else {
        unreachable!()
    };
    assert_eq!(version, NEWER);

    let exe = dir.path().join("Lobby.exe");
    fs::write(&exe, b"the running app").unwrap();
    swap_in(&exe, &file).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), asset);
    assert_eq!(releases.downloads(), 1);
}

#[tokio::test]
async fn a_download_that_does_not_match_its_manifest_is_thrown_away() {
    let asset = app();
    let manifest = Manifest {
        version: NEWER,
        size: asset.len() as u64,
        sha256: sha256_hex(b"some other app"),
        signature: None,
    };
    let releases = FakeReleases::start(manifest, asset).await;
    let dir = tempfile::tempdir().unwrap();
    let client = test_client(&MemoryTokenStore::new());
    let updater = client.updater(releases.feed(), CURRENT, dir.path().to_owned(), timing());

    let failed = until(&mut updater.status(), |s| {
        matches!(s, UpdateStatus::Failed { .. })
    })
    .await;
    assert_eq!(
        failed,
        UpdateStatus::Failed {
            version: NEWER,
            error: UpdateError::Corrupt
        }
    );
    let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert!(left.is_empty(), "nothing is kept: {left:?}");
}

#[tokio::test]
async fn the_running_release_is_never_downloaded() {
    let asset = app();
    let manifest = Manifest {
        version: CURRENT,
        size: asset.len() as u64,
        sha256: sha256_hex(&asset),
        signature: None,
    };
    let releases = FakeReleases::start(manifest, asset).await;
    let dir = tempfile::tempdir().unwrap();
    let client = test_client(&MemoryTokenStore::new());
    let updater = client.updater(releases.feed(), CURRENT, dir.path().to_owned(), timing());

    // The second manifest is served only once the first check is over.
    tokio::time::timeout(WAIT, async {
        while releases.manifests_served() < 2 {
            updater.check_now();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("two checks");
    assert_eq!(releases.downloads(), 0);
    assert_eq!(
        *updater.status().borrow(),
        UpdateStatus::Current(Check::UpToDate)
    );
}

#[tokio::test]
async fn a_feed_that_does_not_answer_is_reported_unreachable() {
    // Hangs up on every request: a refused port takes Windows seconds to give up on.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/releases", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let client = test_client(&MemoryTokenStore::new());
    let feed = ReleaseFeed::at(&base).unwrap();
    let updater = client.updater(feed, CURRENT, dir.path().to_owned(), timing());
    let mut status = updater.status();
    until(&mut status, |s| {
        *s == UpdateStatus::Current(Check::Unreachable)
    })
    .await;
}

fn test_keypair() -> minisign::KeyPair {
    minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
        .expect("keypair")
}

fn sign_asset(kp: &minisign::KeyPair, payload: &[u8], comment: &str) -> String {
    minisign::sign(Some(&kp.pk), &kp.sk, payload, Some(comment), None)
        .expect("sign")
        .to_string()
}

#[tokio::test]
async fn a_signed_release_verifies_and_stages() {
    let kp = test_keypair();
    let asset = app();
    let manifest = Manifest {
        version: NEWER,
        size: asset.len() as u64,
        sha256: sha256_hex(&asset),
        signature: Some(sign_asset(&kp, &asset, &trusted_comment(ASSET, NEWER))),
    };
    let releases = FakeReleases::start(manifest, asset.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let client = test_client(&MemoryTokenStore::new());
    let feed = releases.feed().with_public_key(kp.pk.to_base64());
    let updater = client.updater(feed, CURRENT, dir.path().to_owned(), timing());
    let mut status = updater.status();

    let ready = until(&mut status, |s| matches!(s, UpdateStatus::Ready { .. })).await;
    let UpdateStatus::Ready { version, file } = ready else {
        unreachable!()
    };
    assert_eq!(version, NEWER);
    assert_eq!(fs::read(&file).unwrap(), asset);
}

#[tokio::test]
async fn a_signed_feed_rejects_tampered_payload_wrong_comment_and_missing_signature() {
    let kp = test_keypair();
    let pubkey = kp.pk.to_base64();
    let asset = app();
    let mut tampered = asset.clone();
    tampered[0] ^= 0xFF;

    // 1. Tampered payload (even when the manifest's sha256 matches the tampered bytes).
    let tampered_manifest = Manifest {
        version: NEWER,
        size: tampered.len() as u64,
        sha256: sha256_hex(&tampered),
        signature: Some(sign_asset(&kp, &asset, &trusted_comment(ASSET, NEWER))),
    };
    // 2. Wrong asset filename in the trusted comment.
    let wrong_asset_manifest = Manifest {
        version: NEWER,
        size: asset.len() as u64,
        sha256: sha256_hex(&asset),
        signature: Some(sign_asset(
            &kp,
            &asset,
            &trusted_comment("wrong-asset.exe", NEWER),
        )),
    };
    // 3. Wrong version in the trusted comment (replay of an older signed binary).
    let wrong_version_manifest = Manifest {
        version: NEWER,
        size: asset.len() as u64,
        sha256: sha256_hex(&asset),
        signature: Some(sign_asset(&kp, &asset, &trusted_comment(ASSET, CURRENT))),
    };
    // 4. Missing signature on a keyed feed.
    let missing_sig_manifest = Manifest {
        version: NEWER,
        size: asset.len() as u64,
        sha256: sha256_hex(&asset),
        signature: None,
    };

    for (manifest, served, expect_downloads) in [
        (tampered_manifest, tampered, 1),
        (wrong_asset_manifest, asset.clone(), 1),
        (wrong_version_manifest, asset.clone(), 1),
        (missing_sig_manifest, asset, 0),
    ] {
        let releases = FakeReleases::start(manifest, served).await;
        let dir = tempfile::tempdir().unwrap();
        let client = test_client(&MemoryTokenStore::new());
        let feed = releases.feed().with_public_key(pubkey.clone());
        let updater = client.updater(feed, CURRENT, dir.path().to_owned(), timing());
        let failed = until(&mut updater.status(), |s| {
            matches!(s, UpdateStatus::Failed { .. })
        })
        .await;
        assert_eq!(
            failed,
            UpdateStatus::Failed {
                version: NEWER,
                error: UpdateError::Untrusted,
            }
        );
        assert_eq!(releases.downloads(), expect_downloads);
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert!(left.is_empty(), "nothing is kept: {left:?}");
    }
}
