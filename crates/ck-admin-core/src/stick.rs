use ck_protocol::LocalDateTime;
#[cfg(feature = "legacy-token-builders")]
use {
    crate::error::Error,
    ck_crypto::generate_stick_token,
    ck_protocol::{SCHEMA, Settings, StickConfig, StickId},
    uuid::Uuid,
};

/// The wall clock of this computer, for `created_at`. Falls back to UTC when the time zone cannot
/// be read, which only happens where the operating system hides it.
#[must_use]
pub fn local_now() -> LocalDateTime {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    LocalDateTime::from(time::PrimitiveDateTime::new(now.date(), now.time()))
}

/// The file for a new stick of the older kind: the contest settings with a new id and a secret in the
/// file, and its number among the machines of the contest. Only built with the
/// `legacy-token-builders` feature, which exists so tests can make sticks like the ones made before
/// enrolment: Forge itself never writes a secret into a stick's settings.
///
/// Fails when the settings or the number have problems, so a stick the agent would refuse is never
/// made.
#[cfg(feature = "legacy-token-builders")]
pub fn make_stick_config(
    settings: &Settings,
    machine_number: u32,
    now: LocalDateTime,
) -> Result<StickConfig, Error> {
    let stick_id = StickId::parse(&Uuid::new_v4().to_string()).expect("a UUID is a valid stick id");
    let config = StickConfig {
        schema: SCHEMA,
        stick_id,
        created_at: now,
        token: generate_stick_token(),
        machine_number: Some(machine_number),
        settings: settings.clone(),
    };
    let problems = config.validate();
    if !problems.is_empty() {
        return Err(Error::InvalidProfile(problems));
    }
    Ok(config)
}
