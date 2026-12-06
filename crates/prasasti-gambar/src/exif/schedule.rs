//! The reference's Composite build order (BuildCompositeTags): tags are
//! built by key in alphabetical order, and a tag that needs another
//! Composite tag not yet built in this pass waits for the next pass.

use std::collections::HashSet;

use super::composite_specs::SPECS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Need {
    Require,
    Desire,
    Inhibit,
}

/// One Composite tag of the reference's table.
#[derive(Debug)]
pub(crate) struct Spec {
    pub key: &'static str,
    pub module: &'static str,
    pub name: &'static str,
    /// The tag's Priority, 0 when it has none.
    pub priority: i8,
    /// (index, kind, tag) in index order; a tag may name a group, as `Canon:MinFocalLength`.
    pub deps: &'static [(u8, Need, &'static str)],
}

/// What the scheduler asks of the tags being built.
pub(crate) trait Builder {
    /// Whether a tag is present, the Composite tags built so far included;
    /// `group` is a family 0 or 1 group name.
    fn exists(&self, group: Option<&str>, name: &str) -> bool;
    /// Builds one Composite tag, reporting whether it gave a value.
    fn build(&mut self, spec: &'static Spec) -> bool;
}

/// The keys the reference builds, in build order, for the Composite tables
/// of `modules`.
pub(crate) fn order(modules: &[&str], builder: &mut impl Builder) -> Vec<&'static str> {
    let mut list: Vec<&'static Spec> = SPECS
        .iter()
        .filter(|spec| modules.contains(&spec.module))
        .collect();
    let mut built = Vec::new();
    let mut all_built = false;
    loop {
        let mut not_built: HashSet<&str> = list.iter().map(|spec| spec.name).collect();
        let mut deferred = Vec::new();
        'tags: for spec in &list {
            let mut found = None;
            if spec.deps.is_empty() {
                found = Some(true);
            }
            for &(_, need, tag) in spec.deps {
                let (group, name) = match tag.rsplit_once(':') {
                    Some((group, name)) => (Some(group), name),
                    None => (None, tag),
                };
                match group {
                    Some("Composite") if not_built.contains(name) => {
                        if !(need == Need::Inhibit && all_built) {
                            deferred.push(*spec);
                            continue 'tags;
                        }
                    }
                    None if not_built.contains(name) && need != Need::Inhibit => {
                        deferred.push(*spec);
                        continue 'tags;
                    }
                    _ => {}
                }
                if builder.exists(group, name) {
                    if need == Need::Inhibit {
                        found = Some(false);
                        break;
                    }
                    found = Some(true);
                } else if need == Need::Require {
                    found = Some(false);
                    break;
                }
            }
            match found {
                Some(true) => {
                    not_built.remove(spec.name);
                    if builder.build(spec) {
                        built.push(spec.key);
                    }
                }
                None => {
                    not_built.remove(spec.name);
                }
                Some(false) => {}
            }
        }
        if deferred.is_empty() {
            break;
        }
        if deferred.len() == list.len() {
            if all_built {
                break;
            }
            all_built = true;
        }
        list = deferred;
    }
    built
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_composite_dependency_waits_for_the_next_pass() {
        // Exif-LightValue needs ISO, which Canon-ISO builds earlier in pass
        // one, and ShutterSpeed, which Exif-ShutterSpeed builds after it
        struct Have(Vec<&'static str>);
        impl Builder for Have {
            fn exists(&self, _: Option<&str>, name: &str) -> bool {
                self.0.contains(&name)
            }
            fn build(&mut self, spec: &'static Spec) -> bool {
                let made = matches!(
                    spec.name,
                    "ISO" | "Aperture" | "ShutterSpeed" | "LightValue"
                );
                if made {
                    self.0.push(spec.name);
                }
                made
            }
        }
        let mut have = Have(vec!["FNumber", "ExposureTime", "CameraISO"]);
        let keys = order(&["Canon", "Exif"], &mut have);
        let at = |key: &str| keys.iter().position(|k| *k == key).unwrap();
        assert!(at("Canon-ISO") < at("Exif-Aperture"));
        assert!(at("Exif-ShutterSpeed") < at("Exif-LightValue"));
    }
}
