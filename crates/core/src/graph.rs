//! The order in which referenced projects are verified.

use std::collections::BTreeMap;

/// Most projects in one run. A repository with more should be split, and a generated loop of configs must end.
pub const MAX_PROJECTS: usize = 2_000;

/// Orders projects so that each comes after everything it references.
///
/// `references` lists, for every project, the projects it references. The result depends only on that order.
///
/// # Errors
/// The projects of a cycle, starting and ending with the same one.
pub fn build_order(references: &BTreeMap<String, Vec<String>>, root: &str) -> Result<Vec<String>, Vec<String>> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Open,
        Done,
    }
    let mut states: BTreeMap<&str, State> = BTreeMap::new();
    let mut order = Vec::new();
    // Each project on the current path, and how many of its references were followed.
    let mut path: Vec<(&str, usize)> = vec![(root, 0)];
    states.insert(root, State::Open);
    while let Some((project, followed)) = path.last_mut() {
        let project: &str = project;
        let Some(next) = references.get(project).and_then(|list| list.get(*followed)) else {
            states.insert(project, State::Done);
            order.push(project.to_owned());
            path.pop();
            continue;
        };
        *followed = followed.saturating_add(1);
        match states.get(next.as_str()) {
            Some(State::Done) => {}
            Some(State::Open) => {
                let cycle = path.iter().map(|&(name, _)| name).skip_while(|&name| name != next);
                return Err(cycle.chain([next.as_str()]).map(str::to_owned).collect());
            }
            None => {
                states.insert(next, State::Open);
                path.push((next, 0));
            }
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(edges: &[(&str, &[&str])]) -> Result<Vec<String>, Vec<String>> {
        let references =
            edges.iter().map(|(from, to)| ((*from).to_owned(), to.iter().map(|&to| to.to_owned()).collect())).collect();
        build_order(&references, "root")
    }

    #[test]
    fn dependencies_come_first_and_once() {
        let edges: &[(&str, &[&str])] =
            &[("root", &["b", "a"]), ("a", &["base"]), ("b", &["base", "a"]), ("base", &[])];
        assert_eq!(order(edges), Ok(["base", "a", "b", "root"].map(str::to_owned).to_vec()));
    }

    #[test]
    fn a_cycle_is_named_without_the_way_to_it() {
        let edges: &[(&str, &[&str])] = &[("root", &["a"]), ("a", &["b"]), ("b", &["c"]), ("c", &["a"])];
        assert_eq!(order(edges), Err(["a", "b", "c", "a"].map(str::to_owned).to_vec()));
        assert_eq!(order(&[("root", &["root"])]), Err(vec!["root".to_owned(), "root".to_owned()]));
    }

    #[test]
    fn a_long_chain_does_not_recurse() {
        let name = |at: usize| if at == 0 { "root".to_owned() } else { at.to_string() };
        let references = (0..50_000).map(|at| (name(at), vec![name(at + 1)])).collect();
        assert_eq!(build_order(&references, "root").map(|order| order.len()), Ok(50_001));
    }
}
