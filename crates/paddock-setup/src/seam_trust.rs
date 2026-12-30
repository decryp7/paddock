//! S2 of the test seams (cargo feature `test-seams`; docs/plans/setup-vm-tests-unelevated.md): the protection rule's view of a folder when a test user plays
//! Administrators ([`crate::principals::Mapping::Account`]). It wraps the machine's [`TrustPort`] and changes what the rule is shown, never the rule
//! (`paddock_service::privileged::trust::verify_container` runs unchanged):
//!
//! - the playing account is shown as Administrators in every owner and ACE it reads back, so the owner rule and the "who can change it" rule see
//!   SIDs they trust exactly as they would on a real Program Files;
//! - every folder strictly above the seeded root is shown as a stock trusted folder (SYSTEM owner, SYSTEM and Administrators only): the seeded root is the
//!   root of trust of the test, because the real ancestors of a scratch folder (the runner's work folder, the temp folder) are writable by other accounts.
//!   What is at and below the root is read from the real machine.
//!
//! What this cannot show is named in the plan (G2: real Program Files ancestors; G1: a real wrong owner).

use crate::principals::Mapping;
use paddock_service::privileged::files::FileKind;
use paddock_service::privileged::trust::{
    Ace, Descriptor, Node, SID_SYSTEM, Security, Style, TrustPort, right,
};
use std::io;

/// SYSTEM, the owner of the stock folder shown above the root.
const SYSTEM: &str = SID_SYSTEM;

/// A [`TrustPort`] that maps the playing account and anchors trust at `root`.
pub struct SeamedTrust<P: TrustPort> {
    inner: P,
    root: String,
    mapping: Mapping,
}

impl<P: TrustPort> SeamedTrust<P> {
    /// Wraps `inner`; `root` is the seeded Program Files folder.
    pub fn new(inner: P, root: &str, mapping: Mapping) -> SeamedTrust<P> {
        SeamedTrust {
            inner,
            root: root.to_string(),
            mapping,
        }
    }

    /// Whether `path` is a folder strictly above the root (the root itself and everything below it are read for real).
    fn above_root(&self, path: &str) -> bool {
        let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
        let (path, root) = (norm(path), norm(&self.root));
        path != root && root.starts_with(&format!("{path}\\"))
    }

    fn mapped(&self, mut node: Node) -> Node {
        if let Security::Windows(d) = &mut node.security {
            d.owner = self.mapping.read_sid(&d.owner).into_owned();
            if let Some(dacl) = &mut d.dacl {
                for ace in dacl {
                    ace.sid = self.mapping.read_sid(&ace.sid).into_owned();
                }
            }
        }
        node
    }

    /// The stock trusted folder shown above the root.
    fn stock() -> Node {
        Node {
            kind: FileKind::Dir,
            security: Security::Windows(Descriptor {
                owner: SYSTEM.to_string(),
                dacl: Some(vec![
                    Ace::allow(SYSTEM, right::GENERIC_ALL),
                    Ace::allow(crate::principals::ADMINISTRATORS, right::GENERIC_ALL),
                ]),
            }),
        }
    }
}

impl<P: TrustPort> TrustPort for SeamedTrust<P> {
    fn style(&self) -> Style {
        self.inner.style()
    }
    fn node(&mut self, path: &str) -> io::Result<Option<Node>> {
        if self.above_root(path) {
            return Ok(Some(Self::stock()));
        }
        Ok(self.inner.node(path)?.map(|n| self.mapped(n)))
    }
    fn canonical(&mut self, path: &str) -> io::Result<String> {
        self.inner.canonical(path)
    }
    fn walk(&mut self, path: &str, limit: usize) -> io::Result<Vec<(String, Node)>> {
        let found = self.inner.walk(path, limit)?;
        Ok(found
            .into_iter()
            .map(|(p, n)| (p, self.mapped(n)))
            .collect())
    }
    fn create_dir(&mut self, path: &str) -> io::Result<()> {
        self.inner.create_dir(path)
    }
    fn lock_dir(&mut self, path: &str) -> io::Result<()> {
        self.inner.lock_dir(path)
    }
    fn rename_aside(&mut self, path: &str) -> io::Result<String> {
        self.inner.rename_aside(path)
    }
    fn sweep_aside(&mut self, parent: &str, name: &str, keep: usize) -> io::Result<Vec<String>> {
        self.inner.sweep_aside(parent, name, keep)
    }
    fn remove_tree(&mut self, path: &str) -> io::Result<()> {
        self.inner.remove_tree(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_service::privileged::trust::verify_container;
    use std::collections::HashMap;

    const USER: &str = "S-1-5-21-111-222-333-1001";
    const OTHER: &str = "S-1-5-21-111-222-333-1002";
    const USERS: &str = "S-1-5-32-545";

    /// A machine in memory: path -> node.
    struct Machine(HashMap<String, Node>, Vec<String>);

    fn dir(owner: &str, aces: &[(&str, u32)]) -> Node {
        Node {
            kind: FileKind::Dir,
            security: Security::Windows(Descriptor {
                owner: owner.to_string(),
                dacl: Some(aces.iter().map(|(s, m)| Ace::allow(s, *m)).collect()),
            }),
        }
    }

    impl TrustPort for Machine {
        fn style(&self) -> Style {
            Style::Windows
        }
        fn node(&mut self, path: &str) -> io::Result<Option<Node>> {
            Ok(self.0.get(&path.to_lowercase()).cloned())
        }
        fn canonical(&mut self, path: &str) -> io::Result<String> {
            Ok(path.to_string())
        }
        fn walk(&mut self, path: &str, limit: usize) -> io::Result<Vec<(String, Node)>> {
            self.1.push(format!("walk {path} {limit}"));
            Ok(self.0.clone().into_iter().collect())
        }
        fn create_dir(&mut self, path: &str) -> io::Result<()> {
            self.1.push(format!("create {path}"));
            Ok(())
        }
        fn lock_dir(&mut self, path: &str) -> io::Result<()> {
            self.1.push(format!("lock {path}"));
            Ok(())
        }
        fn rename_aside(&mut self, path: &str) -> io::Result<String> {
            Ok(format!("{path}.old"))
        }
        fn sweep_aside(
            &mut self,
            parent: &str,
            name: &str,
            keep: usize,
        ) -> io::Result<Vec<String>> {
            Ok(vec![format!("{parent} {name} {keep}")])
        }
        fn remove_tree(&mut self, path: &str) -> io::Result<()> {
            self.1.push(format!("remove {path}"));
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }

    /// `C:\` and `C:\work` are writable by Users (as a runner's folders are); `C:\work\root` and below are the test's own, protected, owned by the user.
    fn scratch_machine(owner_of_child: &str) -> Machine {
        let writable = &[
            (SYSTEM, right::GENERIC_ALL),
            (
                USERS,
                right::WRITE_DATA | right::APPEND_DATA | right::DELETE_CHILD,
            ),
        ];
        let own = &[(SYSTEM, right::GENERIC_ALL), (USER, right::GENERIC_ALL)];
        Machine(
            [
                ("c:\\", dir("S-1-5-18", writable)),
                ("c:\\work", dir(USER, writable)),
                ("c:\\work\\root", dir(USER, own)),
                ("c:\\work\\root\\child", dir(owner_of_child, own)),
            ]
            .into_iter()
            .map(|(p, n)| (p.to_string(), n))
            .collect(),
            Vec::new(),
        )
    }

    /// The seam changes only what is read: every change reaches the machine with its own path, and an error comes back.
    #[test]
    fn every_change_goes_to_the_machine_as_it_was_asked() {
        let mapping = Mapping::account(USER).unwrap();
        let mut seamed = SeamedTrust::new(scratch_machine(USER), "C:\\work\\root", mapping);
        let path = "C:\\work\\root\\child";
        seamed.create_dir(path).unwrap();
        seamed.lock_dir(path).unwrap();
        assert_eq!(seamed.rename_aside(path).unwrap(), format!("{path}.old"));
        let swept = seamed.sweep_aside("C:\\work\\root", "child", 3).unwrap();
        assert_eq!(swept, ["C:\\work\\root child 3"]);
        assert!(seamed.remove_tree(path).is_err());
        let walked: HashMap<_, _> = seamed.walk(path, 7).unwrap().into_iter().collect();
        let asked = [
            format!("create {path}"),
            format!("lock {path}"),
            format!("remove {path}"),
            format!("walk {path} 7"),
        ];
        assert_eq!(seamed.inner.1, asked);
        // What is read is shown with Administrators in the user's place.
        let own = &walked["c:\\work\\root\\child"];
        assert_eq!(*own, seamed.mapped(own.clone()));
        let Security::Windows(shown) = &own.security else {
            panic!("{own:?}")
        };
        assert_eq!(shown.owner, "S-1-5-32-544");
    }

    /// The control of the whole seam (ER-33): the same folder is refused by the unchanged rule on the real view of the machine and accepted through the seam.
    #[test]
    fn the_rule_refuses_a_user_owned_scratch_folder_and_accepts_it_only_through_the_seam() {
        let mut real = scratch_machine(USER);
        assert!(
            verify_container(&mut real, "C:\\work\\root\\child").is_err(),
            "unmapped, the user owns it and the ancestors are writable"
        );
        let mapping = Mapping::account(USER).unwrap();
        let mut seamed = SeamedTrust::new(scratch_machine(USER), "C:\\work\\root", mapping.clone());
        assert_eq!(
            verify_container(&mut seamed, "C:\\work\\root\\child"),
            Ok(())
        );
        // The seam is not a free pass: another account's folder, and a child that Users can change, are still refused.
        let mut other = SeamedTrust::new(scratch_machine(OTHER), "C:\\work\\root", mapping.clone());
        assert!(
            verify_container(&mut other, "C:\\work\\root\\child").is_err(),
            "another account owns it: not the playing account"
        );
        let mut open = scratch_machine(USER);
        open.0.insert(
            "c:\\work\\root\\child".into(),
            dir(
                USER,
                &[
                    (SYSTEM, right::GENERIC_ALL),
                    (USER, right::GENERIC_ALL),
                    (USERS, right::DELETE_CHILD),
                ],
            ),
        );
        let mut open = SeamedTrust::new(open, "C:\\work\\root", mapping);
        assert!(
            verify_container(&mut open, "C:\\work\\root\\child").is_err(),
            "Users can delete what is made in it: refused as on a real Program Files"
        );
    }

    #[test]
    fn only_folders_strictly_above_the_root_are_shown_as_stock() {
        let s = SeamedTrust::new(
            scratch_machine(USER),
            "C:\\work\\root",
            Mapping::account(USER).unwrap(),
        );
        for above in ["C:\\", "c:\\work", "C:\\WORK\\"] {
            assert!(s.above_root(above), "{above}");
        }
        for not_above in [
            "C:\\work\\root",
            "c:\\work\\root\\child",
            "C:\\other",
            "C:\\work\\root2",
        ] {
            assert!(!s.above_root(not_above), "{not_above}");
        }
    }
}
