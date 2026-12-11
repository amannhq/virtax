#![allow(clippy::unwrap_used, clippy::expect_used)]

mod fake;

use std::time::{Duration, SystemTime};

use fake::{Fake, failure};
use prost::Message;
use tonic::Code;
use virtax::{Error, Forbidden, Invalid, Missing, Transport, Unavailable, With};
use virtax_client::api::access as api;
use virtax_cluster_proto as cluster;

fn person() -> Option<cluster::Person> {
    Some(cluster::Person {
        id: "person-1".into(),
        email: "ada@example.com".into(),
        name: Some("Ada".into()),
    })
}

fn at(seconds: i64) -> Option<prost_types::Timestamp> {
    Some(prost_types::Timestamp { seconds, nanos: 0 })
}

fn key() -> cluster::ApiKey {
    cluster::ApiKey {
        id: "key_1".into(),
        of: "person-1".into(),
        made: at(1_796_000_000),
        expires: at(1_797_000_000),
        used: None,
        name: "ci".into(),
        labels: [("a".to_owned(), "b".to_owned())].into(),
        tags: vec!["t".into()],
    }
}

#[tokio::test]
async fn each_access_call_sends_what_it_was_given_and_is_one_call() {
    let (fake, client) = Fake::start().await;
    fake.answer(
        "Access.Finish",
        &api::Session {
            token: "tok".into(),
            person: person(),
            until: at(1),
        },
    );
    fake.answer(
        "Access.Paired",
        &api::Session {
            token: "tok".into(),
            person: person(),
            until: at(1),
        },
    );
    fake.answer(
        "Access.Me",
        &api::MeAnswer {
            person: person(),
            with: Some(api::me_answer::With::Session(true)),
        },
    );
    fake.answer(
        "Access.CreateKey",
        &api::CreateKeyAnswer {
            key: Some(key()),
            secret: "vx_secret".into(),
        },
    );
    let access = client.access();
    access.provider().await.unwrap();
    access.begin().await.unwrap();
    access
        .finish("att_1", "https://console.example/back?code=c")
        .await
        .unwrap();
    access.pair(Some("vx on build-7".into())).await.unwrap();
    access.pair(None).await.unwrap();
    access.pairing("ABCD-1234").await.unwrap();
    access.approve("ABCD-1234").await.unwrap();
    access.paired("pair_1").await.unwrap();
    access.me().await.unwrap();
    access.sign_out().await.unwrap();
    let expires = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_000_000);
    access
        .create_key()
        .expires(expires)
        .name("ci")
        .await
        .unwrap();
    access.create_key().await.unwrap();
    access.get_key("key_1").await.unwrap();
    access.list_keys().name("ci").await.unwrap();
    access.update_key("key_1").name("other").await.unwrap();
    access.revoke_key("key_1").await.unwrap();
    let methods: Vec<String> = fake
        .methods()
        .into_iter()
        .filter(|m| m != "Cluster.Leadership")
        .collect();
    assert_eq!(
        methods,
        [
            "Access.Provider",
            "Access.Begin",
            "Access.Finish",
            "Access.Pair",
            "Access.Pair",
            "Access.Pairing",
            "Access.Approve",
            "Access.Paired",
            "Access.Me",
            "Access.SignOut",
            "Access.CreateKey",
            "Access.CreateKey",
            "Access.GetKey",
            "Access.ListKeys",
            "Access.UpdateKey",
            "Access.RevokeKey"
        ]
    );
    let [finish] = fake
        .asked::<api::FinishRequest>("Access.Finish")
        .try_into()
        .unwrap();
    assert_eq!(
        (finish.attempt.as_str(), finish.answer.as_str()),
        ("att_1", "https://console.example/back?code=c")
    );
    let [said, silent] = fake
        .asked::<api::PairRequest>("Access.Pair")
        .try_into()
        .unwrap();
    assert_eq!(
        (said.what.as_deref(), silent.what),
        (Some("vx on build-7"), None)
    );
    let [pairing] = fake
        .asked::<api::PairingRequest>("Access.Pairing")
        .try_into()
        .unwrap();
    assert_eq!(pairing.code, "ABCD-1234");
    let [approve] = fake
        .asked::<api::ApproveRequest>("Access.Approve")
        .try_into()
        .unwrap();
    assert_eq!(approve.code, "ABCD-1234");
    let [paired] = fake
        .asked::<api::PairedRequest>("Access.Paired")
        .try_into()
        .unwrap();
    assert_eq!(paired.pairing, "pair_1");
    let [made, bare] = fake
        .asked::<api::CreateKeyRequest>("Access.CreateKey")
        .try_into()
        .unwrap();
    assert_eq!(made.expires, at(1_797_000_000));
    assert_eq!(made.described.unwrap().name.as_deref(), Some("ci"));
    assert_eq!(
        (bare.expires, bare.described),
        (None, None),
        "never expires unless given"
    );
    let [get] = fake
        .asked::<api::GetKeyRequest>("Access.GetKey")
        .try_into()
        .unwrap();
    assert_eq!(get.key, "key_1");
    let [list] = fake
        .asked::<api::ListKeysRequest>("Access.ListKeys")
        .try_into()
        .unwrap();
    assert_eq!(list.matching.unwrap().name.as_deref(), Some("ci"));
    let [update] = fake
        .asked::<api::UpdateKeyRequest>("Access.UpdateKey")
        .try_into()
        .unwrap();
    assert_eq!(
        (
            update.key.as_str(),
            update.described.unwrap().name.as_deref()
        ),
        ("key_1", Some("other"))
    );
    let [revoke] = fake
        .asked::<api::RevokeKeyRequest>("Access.RevokeKey")
        .try_into()
        .unwrap();
    assert_eq!(revoke.key, "key_1");
}

#[tokio::test]
async fn sessions_keys_and_who_calls_read_back_whole() {
    let (fake, client) = Fake::start().await;
    let access = client.access();
    fake.answer(
        "Access.Provider",
        &api::ProviderAnswer {
            issuer: "https://accounts.google.com".into(),
        },
    );
    assert_eq!(
        access.provider().await.unwrap(),
        "https://accounts.google.com"
    );
    fake.answer(
        "Access.Begin",
        &api::BeginAnswer {
            attempt: "att_1".into(),
            at: "https://idp/auth".into(),
        },
    );
    let begun = access.begin().await.unwrap();
    assert_eq!(
        (begun.attempt.as_str(), begun.at.as_str()),
        ("att_1", "https://idp/auth")
    );
    fake.answer(
        "Access.Pair",
        &api::PairAnswer {
            pairing: "pair_1".into(),
            code: "ABCD-1234".into(),
            at: "https://console/pair".into(),
        },
    );
    let pair = access.pair(None).await.unwrap();
    assert_eq!(
        (pair.pairing.as_str(), pair.code.as_str(), pair.at.as_str()),
        ("pair_1", "ABCD-1234", "https://console/pair")
    );
    fake.answer(
        "Access.Pairing",
        &api::PairingAnswer {
            what: Some("vx".into()),
            since: at(5),
        },
    );
    let waiting = access.pairing("ABCD-1234").await.unwrap();
    assert_eq!(
        (waiting.what.as_deref(), waiting.since),
        (
            Some("vx"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(5))
        )
    );
    fake.answer(
        "Access.Approve",
        &api::ApproveAnswer {
            approved: "person-1".into(),
        },
    );
    assert_eq!(
        access.approve("ABCD-1234").await.unwrap().as_str(),
        "person-1"
    );
    fake.answer(
        "Access.Paired",
        &api::Session {
            token: "tok-1".into(),
            person: person(),
            until: at(9),
        },
    );
    let session = access.paired("pair_1").await.unwrap();
    assert_eq!(
        (
            session.person.id.as_str(),
            session.person.email.as_str(),
            session.person.name.as_deref()
        ),
        ("person-1", "ada@example.com", Some("Ada"))
    );
    assert_eq!(
        session.until,
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(9))
    );
    assert_eq!(
        format!("{:?}", session.token),
        "SessionToken(…)",
        "the token never shows"
    );

    fake.answer(
        "Access.Me",
        &api::MeAnswer {
            person: person(),
            with: Some(api::me_answer::With::Key("key_1".into())),
        },
    );
    let me = access.me().await.unwrap();
    assert_eq!(me.with, With::Key("key_1".into()));
    fake.answer(
        "Access.Me",
        &api::MeAnswer {
            person: person(),
            with: Some(api::me_answer::With::Session(true)),
        },
    );
    assert_eq!(access.me().await.unwrap().with, With::Session);
    fake.answer(
        "Access.Me",
        &api::MeAnswer {
            person: person(),
            with: None,
        },
    );
    let error = access.me().await.unwrap_err();
    assert!(
        matches!(error, Error::Transport(Transport::Broken { .. })),
        "{error:?}"
    );

    fake.answer(
        "Access.CreateKey",
        &api::CreateKeyAnswer {
            key: Some(key()),
            secret: "vx_secret".into(),
        },
    );
    let (made, secret) = access.create_key().await.unwrap();
    assert_eq!(
        (made.id.as_str(), made.of.as_str(), made.name.as_str()),
        ("key_1", "person-1", "ci")
    );
    assert_eq!(
        made.expires,
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_000_000))
    );
    assert_eq!(made.used, None);
    assert_eq!(format!("{secret:?}"), "ApiKey(…)", "the secret never shows");
    fake.answer(
        "Access.ListKeys",
        &api::ListKeysAnswer {
            keys: vec![
                key(),
                cluster::ApiKey {
                    id: "key_2".into(),
                    ..key()
                },
            ],
        },
    );
    let keys = access.list_keys().await.unwrap();
    assert_eq!(
        keys.iter().map(|key| key.id.as_str()).collect::<Vec<_>>(),
        ["key_1", "key_2"]
    );
    fake.answer(
        "Access.RevokeKey",
        &api::RevokeKeyAnswer {
            revoked: "key_1".into(),
        },
    );
    assert_eq!(access.revoke_key("key_1").await.unwrap().as_str(), "key_1");
    fake.answer(
        "Access.SignOut",
        &api::SignOutAnswer {
            signed_out: "person-1".into(),
        },
    );
    assert_eq!(access.sign_out().await.unwrap().as_str(), "person-1");
}

#[tokio::test]
async fn every_failure_of_access_comes_as_its_class_with_its_fields() {
    let (fake, client) = Fake::start().await;
    let access = client.access();
    fake.fail(
        "Access.Provider",
        failure(
            Code::Unavailable,
            "the configuration names no provider to sign in with",
            "virtax.control.access.NoProvider",
            api::NoProvider {}.encode_to_vec(),
        ),
    );
    let error = access.provider().await.unwrap_err();
    assert!(
        matches!(error, Error::Unavailable(Unavailable::NoProvider)),
        "{error:?}"
    );
    fake.fail(
        "Access.Finish",
        failure(
            Code::NotFound,
            "no such sign-in is under way; it may have taken too long",
            "virtax.control.access.NoSuchAttempt",
            api::NoSuchAttempt {}.encode_to_vec(),
        ),
    );
    let error = access.finish("att_9", "x").await.unwrap_err();
    assert!(
        matches!(error, Error::Missing(Missing::NoSuchAttempt)),
        "{error:?}"
    );
    fake.fail(
        "Access.Finish",
        failure(
            Code::InvalidArgument,
            "the provider's answer does not vouch for anyone",
            "virtax.control.access.Refused",
            api::Refused {}.encode_to_vec(),
        ),
    );
    let error = access.finish("att_1", "x").await.unwrap_err();
    assert!(
        matches!(error, Error::Invalid(Invalid::Refused)),
        "{error:?}"
    );
    fake.fail(
        "Access.Finish",
        failure(
            Code::PermissionDenied,
            "the provider vouches for this person, and the configuration does not let them in",
            "virtax.control.access.NotAdmitted",
            api::NotAdmitted {
                email: "eve@example.com".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = access.finish("att_1", "x").await.unwrap_err();
    assert!(
        matches!(&error, Error::Forbidden(Forbidden::NotAdmitted { email }) if email == "eve@example.com"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "the provider vouches for this person, and the configuration does not let them in (email eve@example.com)"
    );
    fake.fail(
        "Access.Paired",
        failure(
            Code::NotFound,
            "no program is waiting with this code; it may have taken too long",
            "virtax.control.access.NoSuchPairing",
            api::NoSuchPairing {}.encode_to_vec(),
        ),
    );
    let error = access.paired("pair_9").await.unwrap_err();
    assert!(
        matches!(error, Error::Missing(Missing::NoSuchPairing)),
        "{error:?}"
    );
    fake.fail(
        "Access.GetKey",
        failure(
            Code::NotFound,
            "no such API key",
            "virtax.control.access.NoSuchKey",
            api::NoSuchKey {
                key: "key_9".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = access.get_key("key_9").await.unwrap_err();
    assert!(
        matches!(&error, Error::Missing(Missing::NoSuchKey { key }) if key.as_str() == "key_9"),
        "{error:?}"
    );
    fake.fail(
        "Access.RevokeKey",
        failure(
            Code::PermissionDenied,
            "only a person who is signed in can do this, not an API key",
            "virtax.control.access.NeedsPerson",
            api::NeedsPerson {}.encode_to_vec(),
        ),
    );
    let error = access.revoke_key("key_1").await.unwrap_err();
    assert!(
        matches!(error, Error::Forbidden(Forbidden::NeedsPerson)),
        "{error:?}"
    );
}
