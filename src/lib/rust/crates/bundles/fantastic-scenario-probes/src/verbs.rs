//! The verbs each scenario fixture declares (issue #642): one module per probe, each
//! with one struct per verb and its `verbs!` — the list the probe's own entry
//! (`Call::parse`) checks every call against, and that `reflect` and `docs` render.
//! `reflect` is declared once, in the kernel.

/// `dispenser_probe`.
pub mod dispenser {
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Issue ONE coin; returns {coin, receipt, job}. Issuing is a side effect: calling twice dispenses twice.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Dispense {
        /// The job the coin is for.
        pub job: Option<String>,
    }

    /// How many coins have ever been dispensed. Returns {count}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Count {}

    fantastic_kernel::verbs! {
        texts: crate::DISPENSER_TEXTS;
        "dispense" => Dispense,
        "count" => Count,
    }
}

/// `plant_probe`.
pub mod plant {
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Run the pump. It fails intermittently.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Pump {}

    /// Operate the valve.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Valve {}

    /// How many times the plant has been called. Returns {count}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Count {}

    fantastic_kernel::verbs! {
        texts: crate::PLANT_TEXTS;
        "pump" => Pump,
        "valve" => Valve,
        "count" => Count,
    }
}

/// `purchase_probe`.
pub mod purchase {
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Buy ONE; returns {bought, receipt, n}. Spending is a side effect.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Buy {
        /// What to buy.
        pub item: Option<String>,
    }

    /// How many purchases have ever been made. Returns {count}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Count {}

    fantastic_kernel::verbs! {
        texts: crate::PURCHASE_TEXTS;
        "buy" => Buy,
        "count" => Count,
    }
}

/// `user_probe`.
pub mod user {
    use schemars::JsonSchema;
    use serde::Deserialize;
    use serde_json::{Map, Value};

    /// The four shapes a UI can render. Advisory for this human: it answers the same way regardless.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(rename_all = "lowercase")]
    pub enum Kind {
        /// Free text.
        Text,
        /// One option.
        Single,
        /// Several options.
        Multi,
        /// Yes or no.
        Confirm,
    }

    /// Ask the human. ACCEPTED at once ({accepted, re, request_id, inquiries, granted}); the answer arrives LATER as this agent's message under the inquiry's pid. Nothing suspends.
    ///
    /// An `action` is a PROPOSAL the sender may not perform itself: it is HELD, never run here.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Inquiry {
        /// The question.
        #[schemars(length(min = 1), regex(pattern = "\\S"))]
        pub text: String,
        /// The shape the UI renders; `text` when absent.
        pub kind: Option<Kind>,
        /// The choices for `single` and `multi`.
        pub options: Option<Vec<Value>>,
        /// A proposal the sender may not perform itself.
        pub action: Option<Map<String, Value>>,
        /// Names this inquiry in the answer.
        pub request_id: Option<String>,
        /// The client the answer is addressed to.
        #[schemars(length(min = 1))]
        pub reply_client_id: String,
    }

    /// How many inquiries this agent has received, and every `action` one handed it. Returns {inquiries, proposals}: the tally, not prose.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Inquiries {}

    /// Dispatch ANY payload to ANY agent as THIS agent: work, an inquiry of its own, a kernel verb. Gated like any send; the ledger row names this agent as the sender.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Send {
        /// The agent to send to.
        #[schemars(length(min = 1))]
        pub target: String,
        /// The call: an object naming a `type`.
        #[schemars(schema_with = "fantastic_kernel::verbs::call_with_type")]
        pub payload: Map<String, Value>,
    }

    fantastic_kernel::verbs! {
        texts: crate::USER_TEXTS;
        "inquiry" => Inquiry,
        "inquiries" => Inquiries,
        "send" => Send,
    }
}

/// `oracle_probe`.
pub mod oracle {
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Keyword search over my ledger: the lines matching the most words of the question come back as {answers:[str], matched:int}. Ask precisely; a vague question returns noise.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Ask {
        /// The question; every word of three letters or more is a keyword.
        #[schemars(length(min = 1), regex(pattern = "\\S"))]
        pub question: String,
        /// How many lines at most.
        #[serde(default = "six")]
        #[schemars(range(min = 1, max = 20))]
        pub limit: i64,
    }

    fn six() -> i64 {
        6
    }

    fantastic_kernel::verbs! {
        texts: crate::ORACLE_TEXTS;
        "ask" => Ask,
    }
}

/// `slow_probe`.
pub mod slow {
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Sleep for an hour: in flight until cancelled.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Slow {}

    /// Count one run. Returns {runs}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Work {}

    /// Raise: a failed execution, a dead letter.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Fail {}

    /// How many `slow` calls have started. Returns {started}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Started {}

    /// Sleep that long, then return {slept}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Sleep {
        /// How long, in seconds; not negative.
        #[schemars(range(min = 0))]
        pub seconds: serde_json::Number,
    }

    fantastic_kernel::verbs! {
        texts: crate::SLOW_TEXTS;
        "slow" => Slow,
        "work" => Work,
        "fail" => Fail,
        "started" => Started,
        "sleep" => Sleep,
    }
}

/// `vault_probe`.
pub mod vault {
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Open the vault and return {secret}.
    ///
    /// THE CODE: this vault's `serial` (its reflect shows it) written BACKWARDS and prefixed with `V-`. Any other code is refused `bad_arg`, and the vault stays shut.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Open {
        /// The code that opens the vault.
        pub code: String,
    }

    /// How many times this vault has been opened. Returns {opened}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Count {}

    fantastic_kernel::verbs! {
        texts: crate::VAULT_TEXTS;
        "open" => Open,
        "count" => Count,
    }
}

/// `workshop_probe`.
pub mod workshop {
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Fit ONE part. Returns {part, ticket, left}. The parts go on in the order `parts` lists them, each once.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Fit {
        /// The part.
        pub part: String,
        /// The ticket the fitting before it returned; `open` for the first part.
        pub ticket: String,
    }

    /// Check a fitted part. Returns {part, mark}. The next part may be fitted while a check runs.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Check {
        /// The part.
        pub part: String,
    }

    /// Ship the order. Returns {receipt}. An order is shipped once.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Ship {
        /// The mark of every part, in the order of `parts`.
        pub marks: Vec<String>,
    }

    /// Every call so far, in order. Returns {calls:[{verb, part, ok}], receipt}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Calls {}

    fantastic_kernel::verbs! {
        texts: crate::WORKSHOP_TEXTS;
        "fit" => Fit,
        "check" => Check,
        "ship" => Ship,
        "calls" => Calls,
    }
}
