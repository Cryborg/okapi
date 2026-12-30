//! Which groups a run shows and which it cleans.

use std::collections::BTreeSet;

use okapi_engine::{Category, Origin, OriginKey, checked_by_default};

/// What a run does with a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Selected for removal: what `--clean` removes, or would remove.
    Selected,
    /// Shown, but outside the categories asked for.
    OutsideCategories,
    /// Never removed unless chosen: a cache reset, a maintenance operation,
    /// a folder the user chose or the trash (invariant 5), or what may not
    /// come back; a run never chooses one.
    NotPreselected,
    /// Its removal needs the administrator, through the privileged helper.
    NeedsAdmin,
    /// Selected by default, but the user unchecked it among the Cleaner's
    /// results: the automatic cleaning leaves it.
    Unchecked,
}

/// The fate of a group of rules `origins`: a group belongs to the categories
/// asked for (all when none) if one of its rules does, and is unchecked if
/// one of its rules is in `unchecked`, which only ever takes a group away.
pub fn decide(
    origins: &[Origin],
    selected_by_default: bool,
    needs_admin: bool,
    categories: &BTreeSet<Category>,
    unchecked: &BTreeSet<OriginKey>,
) -> Decision {
    if !Category::is_chosen(&Category::of_group(origins), categories) {
        Decision::OutsideCategories
    } else if checked_by_default(selected_by_default, needs_admin) {
        if origins
            .iter()
            .any(|origin| unchecked.contains(&origin.key()))
        {
            Decision::Unchecked
        } else {
            Decision::Selected
        }
    } else if !selected_by_default {
        Decision::NotPreselected
    } else {
        Decision::NeedsAdmin
    }
}

/// A rule as the rules name it: the subcategory of a system target, the
/// identifier of an application rule; a folder the user chose by its path;
/// the trash of a volume by its label and where the volume is mounted.
pub fn rule_name(origin: &Origin) -> String {
    match origin {
        Origin::SystemTarget { subcategory, .. } | Origin::SystemFile { subcategory, .. } => {
            subcategory.to_string()
        }
        Origin::App { id, .. } => id.to_string(),
        Origin::Browser { browser, directory } => format!("{}/{directory}", browser.key()),
        Origin::Custom { folder } => folder.path().display().to_string(),
        Origin::VolumeTrash {
            subcategory,
            mount_point,
        } => format!("{subcategory}:{}", mount_point.display()),
    }
}

#[cfg(test)]
mod tests {
    use okapi_engine::AppFile;
    use okapi_rules::RuleId;

    use super::*;

    fn app(file: AppFile, id: &str) -> Origin {
        Origin::App {
            file,
            id: RuleId::try_from(id.to_owned()).unwrap(),
        }
    }

    fn categories(list: &[Category]) -> BTreeSet<Category> {
        list.iter().copied().collect()
    }

    #[test]
    fn a_system_target_is_never_cleaned_by_apps() {
        let target = Origin::SystemTarget {
            subcategory: okapi_rules::Label::try_from("Temp".to_owned()).unwrap(),
            path: okapi_rules::TemplatePath::try_from("/tmp".to_owned()).unwrap(),
        };
        assert_eq!(
            decide(
                &[target],
                true,
                false,
                &categories(&[Category::Apps]),
                &BTreeSet::new()
            ),
            Decision::OutsideCategories,
        );
    }

    #[test]
    fn a_shared_root_belongs_to_the_categories_of_each_of_its_rules() {
        let unity = [
            app(AppFile::Apps, "unity"),
            app(AppFile::GpuCache, "unity-cache"),
        ];
        for asked in [Category::Apps, Category::Gpu] {
            assert_eq!(
                decide(&unity, true, false, &categories(&[asked]), &BTreeSet::new()),
                Decision::Selected,
                "{asked:?}"
            );
        }
        assert_eq!(
            decide(
                &unity,
                true,
                false,
                &categories(&[Category::Gaming]),
                &BTreeSet::new()
            ),
            Decision::OutsideCategories
        );
    }

    #[test]
    fn only_preselected_groups_that_need_no_administrator_are_cleaned() {
        let pip = [app(AppFile::Apps, "pip")];
        let decided = |selected_by_default, needs_admin| {
            decide(
                &pip,
                selected_by_default,
                needs_admin,
                &BTreeSet::new(),
                &BTreeSet::new(),
            )
        };
        assert_eq!(decided(true, false), Decision::Selected);
        assert_eq!(decided(false, false), Decision::NotPreselected);
        assert_eq!(decided(true, true), Decision::NeedsAdmin);
        assert_eq!(
            decided(false, true),
            Decision::NotPreselected,
            "a reset stays a reset, administrator or not"
        );
    }

    #[test]
    fn a_group_unchecked_in_the_cleaner_is_never_cleaned_automatically() {
        let pip = app(AppFile::Apps, "pip");
        let npm = app(AppFile::Apps, "npm");
        let unchecked = BTreeSet::from([pip.key()]);
        let decided =
            |origins: &[Origin]| decide(origins, true, false, &BTreeSet::new(), &unchecked);
        assert_eq!(decided(std::slice::from_ref(&pip)), Decision::Unchecked);
        assert_eq!(
            decided(&[npm.clone(), pip]),
            Decision::Unchecked,
            "a root shared with a rule unchecked"
        );
        assert_eq!(decided(&[npm]), Decision::Selected);
    }

    #[test]
    fn choices_kept_never_select_a_group() {
        let pip = app(AppFile::Apps, "pip");
        let others = BTreeSet::from([app(AppFile::Apps, "npm").key()]);
        for unchecked in [BTreeSet::new(), others, BTreeSet::from([pip.key()])] {
            for (selected_by_default, needs_admin) in [(false, false), (false, true), (true, true)]
            {
                assert_ne!(
                    decide(
                        std::slice::from_ref(&pip),
                        selected_by_default,
                        needs_admin,
                        &BTreeSet::new(),
                        &unchecked
                    ),
                    Decision::Selected,
                    "{unchecked:?}"
                );
            }
        }
    }
}
