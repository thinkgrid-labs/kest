//! Forces the locked flags onto a project's compiler options.

use kest_core::policy::{CompilerFlag, LockedFlag};
use tsrs_core::{CompilerOptions, Tristate};

/// Checkers per program. Upstream documents that diagnostics can depend on the count, so it is fixed instead of
/// following the machine or the project.
const CHECKERS: i64 = 4;

/// Overrides `options` with `locked`, and returns the flags the project had set against the policy.
pub(crate) fn enforce(options: &mut CompilerOptions, locked: &[LockedFlag]) -> Vec<LockedFlag> {
    // `checkJs` also turns JavaScript input on, so it is only forced where the project already has it.
    let has_js = options.allow_js.is_true() || options.check_js.is_true();
    let mut weakened = Vec::new();
    for &lock in locked {
        if lock.flag == CompilerFlag::CheckJs && !has_js {
            continue;
        }
        let required = if lock.required { Tristate::True } else { Tristate::False };
        let current = field(options, lock.flag);
        if *current != Tristate::Unknown && *current != required {
            weakened.push(lock);
        }
        *current = required;
    }
    prepare(options);
    weakened
}

/// Leaves the project's own strictness in place, but not the switch that turns checking off altogether: an error hidden
/// by it is still an error the project has.
pub(crate) fn as_configured(options: &mut CompilerOptions) {
    options.no_check = Tristate::False;
    prepare(options);
}

/// Settings every analysis runs with.
fn prepare(options: &mut CompilerOptions) {
    options.checkers = Some(CHECKERS);
    options.run_external_code = Tristate::False;
    // The policy alone decides what may be written. The compiler would also refuse what a baseline accepted.
    options.no_emit_on_error = Tristate::False;
}

/// The match is exhaustive, so a flag added to the policy does not compile until it is enforced here.
fn field(options: &mut CompilerOptions, flag: CompilerFlag) -> &mut Tristate {
    match flag {
        CompilerFlag::AllowUnreachableCode => &mut options.allow_unreachable_code,
        CompilerFlag::AlwaysStrict => &mut options.always_strict,
        CompilerFlag::CheckJs => &mut options.check_js,
        CompilerFlag::NoCheck => &mut options.no_check,
        CompilerFlag::NoFallthroughCasesInSwitch => &mut options.no_fallthrough_cases_in_switch,
        CompilerFlag::NoImplicitAny => &mut options.no_implicit_any,
        CompilerFlag::NoImplicitReturns => &mut options.no_implicit_returns,
        CompilerFlag::NoImplicitThis => &mut options.no_implicit_this,
        CompilerFlag::NoUncheckedIndexedAccess => &mut options.no_unchecked_indexed_access,
        CompilerFlag::Strict => &mut options.strict,
        CompilerFlag::StrictBindCallApply => &mut options.strict_bind_call_apply,
        CompilerFlag::StrictBuiltinIteratorReturn => &mut options.strict_builtin_iterator_return,
        CompilerFlag::StrictFunctionTypes => &mut options.strict_function_types,
        CompilerFlag::StrictNullChecks => &mut options.strict_null_checks,
        CompilerFlag::StrictPropertyInitialization => &mut options.strict_property_initialization,
        CompilerFlag::UseUnknownInCatchVariables => &mut options.use_unknown_in_catch_variables,
    }
}

#[cfg(test)]
mod tests {
    use kest_core::policy::LOCKED_FLAGS;

    use super::*;

    #[test]
    fn every_flag_can_be_weakened_and_is_restored() {
        for &lock in LOCKED_FLAGS {
            let mut options = CompilerOptions { allow_js: Tristate::True, ..Default::default() };
            *field(&mut options, lock.flag) = if lock.required { Tristate::False } else { Tristate::True };
            assert_eq!(enforce(&mut options, LOCKED_FLAGS), [lock]);
            for &other in LOCKED_FLAGS {
                assert_eq!(field(&mut options, other.flag).is_true(), other.required, "{}", other.name);
            }
        }
    }

    #[test]
    fn unset_flags_are_forced_without_a_warning() {
        let mut options = CompilerOptions::default();
        assert_eq!(enforce(&mut options, LOCKED_FLAGS), []);
        assert!(options.strict.is_true() && options.no_implicit_returns.is_true());
        assert_eq!(options.check_js, Tristate::Unknown, "must not turn JavaScript input on");
    }
}
