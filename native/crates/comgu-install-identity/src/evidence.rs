use super::ObservationError;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct ObjectFacts {
    pub volume: u64,
    pub id: [u8; 16],
    pub attributes: u32,
    pub directory: bool,
    pub attributes_consistent: bool,
    pub reparse_or_special: bool,
    pub owner_matches: bool,
    pub delete_pending: bool,
    pub links: u32,
    pub size: i64,
    pub created: i64,
    pub written: i64,
    pub changed: i64,
}

pub(super) type Objects = [ObjectFacts; 3];

fn admissible([parent, directory, program]: &Objects) -> bool {
    let ordinary = |object: &ObjectFacts| {
        object.volume != 0
            && object.id != [0; 16]
            && object.attributes_consistent
            && !object.reparse_or_special
            && object.owner_matches
            && !object.delete_pending
            && object.links != 0
            && object.created > 0
            && object.written > 0
            && object.changed > 0
    };
    ordinary(parent)
        && ordinary(directory)
        && ordinary(program)
        && parent.directory
        && directory.directory
        && !program.directory
        && program.links == 1
        && program.size > 0
        && parent.volume == directory.volume
        && parent.volume == program.volume
        && parent.id != directory.id
        && parent.id != program.id
        && directory.id != program.id
}

pub(super) fn verify(
    before: &Objects,
    after: &Objects,
    expected: Option<&Objects>,
) -> Result<(), ObservationError> {
    if before != after || expected.is_some_and(|original| before != original) {
        return Err(ObservationError::Changed);
    }
    if !admissible(before) {
        return Err(ObservationError::Ineligible);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ordinary() -> Objects {
        let p = ObjectFacts {
            volume: 1,
            id: [1; 16],
            attributes: 16,
            directory: true,
            attributes_consistent: true,
            reparse_or_special: false,
            owner_matches: true,
            delete_pending: false,
            links: 1,
            size: 0,
            created: 1,
            written: 2,
            changed: 3,
        };
        [
            p,
            ObjectFacts { id: [2; 16], ..p },
            ObjectFacts {
                id: [3; 16],
                attributes: 32,
                directory: false,
                size: 16,
                ..p
            },
        ]
    }

    #[test]
    fn unchanged_ordinary_tuple_is_evidence_only() {
        let original = ordinary();
        assert_eq!(verify(&original, &original, None), Ok(()));
        assert_eq!(verify(&original, &original, Some(&original)), Ok(()));
    }

    #[test]
    fn owner_reparse_and_delete_state_are_checked_for_each_object() {
        for index in 0..3 {
            for alter in [
                (|o: &mut ObjectFacts| o.owner_matches = false) as fn(&mut ObjectFacts),
                |o| o.reparse_or_special = true,
                |o| o.delete_pending = true,
                |o| o.links = 0,
                |o| o.attributes_consistent = false,
                |o| o.id = [0; 16],
                |o| o.volume = 0,
                |o| o.changed = 0,
            ] {
                let mut objects = ordinary();
                alter(&mut objects[index]);
                assert_eq!(
                    verify(&objects, &objects, None),
                    Err(ObservationError::Ineligible)
                );
            }
        }
    }

    #[test]
    fn ambiguous_role_volume_and_identity_are_not_admitted() {
        let mut all = ordinary();
        all[1].volume = 2;
        assert_eq!(verify(&all, &all, None), Err(ObservationError::Ineligible));
        for (first, last) in [(0, 1), (1, 2), (0, 2)] {
            let mut all = ordinary();
            all[first].id = all[last].id;
            assert_eq!(verify(&all, &all, None), Err(ObservationError::Ineligible));
        }
        for i in 0..3 {
            let mut all = ordinary();
            all[i].directory ^= true;
            assert_eq!(verify(&all, &all, None), Err(ObservationError::Ineligible));
        }
        let mut all = ordinary();
        all[2].links = 2;
        assert_eq!(verify(&all, &all, None), Err(ObservationError::Ineligible));
        all[2].links = 1;
        all[2].size = 0;
        assert_eq!(verify(&all, &all, None), Err(ObservationError::Ineligible));
    }

    #[test]
    fn unstable_or_replaced_observation_is_changed_not_proven() {
        let original = ordinary();
        for alter in [
            (|o: &mut ObjectFacts| o.id = [4; 16]) as fn(&mut ObjectFacts),
            |o| o.changed += 1,
            |o| o.attributes ^= 32,
            |o| o.written += 1,
            |o| o.size += 1,
            |o| o.delete_pending = true,
            |o| o.owner_matches = false,
        ] {
            let mut second = original;
            alter(&mut second[2]);
            assert_eq!(
                verify(&original, &second, None),
                Err(ObservationError::Changed)
            );
            assert_eq!(
                verify(&second, &second, Some(&original)),
                Err(ObservationError::Changed)
            );
        }
    }
}
