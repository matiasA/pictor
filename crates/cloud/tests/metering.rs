use agent_editor_cloud::accounts::Plan;
use agent_editor_cloud::agent::{AgentRunner, ScriptedAgent};
use agent_editor_cloud::billing::{Billing, BillingEvent, MockBilling};
use agent_editor_cloud::{Service, ServiceError};
use agent_editor_core::command::LayerKindTag;
use agent_editor_core::{Command, Rgba};

fn raster(name: &str) -> Command {
    Command::AddLayer {
        name: name.into(),
        kind: LayerKindTag::Raster,
        fill: Some(Rgba::WHITE),
        width: None,
        height: None,
        content: None,
        effects: vec![],
        index: None,
    }
}

/// A service with one account on a tiny plan, returning (service, api_key, session).
fn setup(credits: i64) -> (Service, String, uuid::Uuid) {
    let svc = Service::new();
    let plan = Plan { name: "test".into(), price_cents: 0, monthly_credits: credits };
    let acc = svc.accounts.create("u@test.com", &plan);
    let key = acc.api_key.clone();
    let session = svc.create_session(&key, "doc", 64, 64).unwrap();
    (svc, key, session)
}

#[test]
fn command_charges_credits() {
    let (svc, key, session) = setup(10);
    let out = svc.execute(&key, session, raster("bg")).unwrap();
    assert_eq!(out.charged, 1);
    assert_eq!(out.credits_remaining, 9);
    assert_eq!(svc.accounts.balance(&key), Some(9));
}

#[test]
fn rejected_command_is_refunded() {
    let (svc, key, session) = setup(10);
    // target a nonexistent layer → editor rejects → must refund.
    let err = svc
        .execute(&key, session, Command::SetOpacity { target: "ghost".into(), opacity: 0.5 })
        .unwrap_err();
    assert!(matches!(err, ServiceError::Edit(_)));
    assert_eq!(svc.accounts.balance(&key), Some(10), "no charge for a rejected command");
}

#[test]
fn out_of_credits_returns_payment_required_shape() {
    let (svc, key, session) = setup(1);
    svc.execute(&key, session, raster("a")).unwrap(); // spends the 1 credit
    let err = svc.execute(&key, session, raster("b")).unwrap_err();
    match err {
        ServiceError::InsufficientCredits { needed, balance } => {
            assert_eq!(needed, 1);
            assert_eq!(balance, 0);
        }
        other => panic!("expected InsufficientCredits, got {other:?}"),
    }
    // balance untouched
    assert_eq!(svc.accounts.balance(&key), Some(0));
}

#[test]
fn unknown_api_key_is_unauthorized() {
    let (svc, _key, session) = setup(10);
    let err = svc.execute("sk_live_bogus", session, raster("x")).unwrap_err();
    assert!(matches!(err, ServiceError::Unauthorized));
}

#[test]
fn sessions_are_isolated_per_account() {
    let svc = Service::new();
    let a = svc.accounts.create("a@test.com", &Plan::starter());
    let b = svc.accounts.create("b@test.com", &Plan::starter());
    let sa = svc.create_session(&a.api_key, "a-doc", 32, 32).unwrap();

    // B cannot touch A's session → looks like "not found" (no existence leak).
    let err = svc.execute(&b.api_key, sa, raster("x")).unwrap_err();
    assert!(matches!(err, ServiceError::SessionNotFound));
    // and B was refunded (balance intact).
    assert_eq!(svc.accounts.balance(&b.api_key), Some(Plan::starter().monthly_credits));
}

#[test]
fn full_render_costs_more_than_preview() {
    use agent_editor_core::render::RenderOpts;
    let (svc, key, session) = setup(100);
    svc.execute(&key, session, raster("bg")).unwrap(); // -1 → 99

    let (_png, after_preview) = svc
        .render_png(&key, session, RenderOpts::Preview { max_dim: 32 })
        .unwrap();
    assert_eq!(after_preview, 99, "preview is free");

    let (_png, after_full) = svc.render_png(&key, session, RenderOpts::Full).unwrap();
    assert_eq!(after_full, 94, "full render costs 5");
}

#[test]
fn batch_is_charged_as_sum_one_undo() {
    let (svc, key, session) = setup(100);
    let out = svc
        .execute_batch(&key, session, vec![raster("a"), raster("b"), raster("c")])
        .unwrap();
    assert_eq!(out.charged, 3);
    assert_eq!(svc.accounts.balance(&key), Some(97));
}

#[test]
fn scripted_agent_runs_metered() {
    let (svc, key, session) = setup(100);
    let agent = ScriptedAgent::new(vec![raster("sky"), raster("fg")]);
    let summary = agent.run("make a scene", &svc, &key, session).unwrap();
    assert_eq!(summary.steps, 2);
    // base (1) + 2 commands (1 each) = 3
    assert_eq!(summary.credits_spent, 3);
    assert_eq!(svc.accounts.balance(&key), Some(97));
}

#[test]
fn billing_renewal_grants_credits() {
    let (svc, key, session) = setup(2);
    svc.execute(&key, session, raster("a")).unwrap(); // -1 → 1
    MockBilling.handle(
        BillingEvent::SubscriptionRenewed { api_key: key.clone(), plan: Plan::pro() },
        &svc.accounts,
    );
    assert_eq!(svc.accounts.balance(&key), Some(1 + Plan::pro().monthly_credits));
}
