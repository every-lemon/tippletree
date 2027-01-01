use tipple_tools::{
    dependency_order, ordered_items, ready_items, validate_dependencies, TodoItem, TodoStatus,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next() % bound
        }
    }
}

fn status_cycle(index: u64) -> TodoStatus {
    match index % 3 {
        0 => TodoStatus::Pending,
        1 => TodoStatus::InProgress,
        _ => TodoStatus::Completed,
    }
}

fn random_dag(rng: &mut Rng) -> Vec<TodoItem> {
    let count = 1 + rng.below(10) as usize;
    let mut items = Vec::new();
    for index in 0..count {
        let mut depends_on = Vec::new();
        for earlier in 0..index {
            if rng.below(3) == 0 {
                depends_on.push(format!("t{earlier}"));
            }
        }
        items.push(TodoItem {
            id: format!("t{index}"),
            content: format!("task {index} é中文😀"),
            status: status_cycle(rng.next()),
            depends_on,
        });
    }
    items
}

#[test]
fn random_dags_order_dependencies_first_and_report_ready_work() {
    let mut rng = Rng(0x0123_4567_89ab_cdef);
    for _ in 0..200 {
        let items = random_dag(&mut rng);
        validate_dependencies(&items).expect("random dag validates");
        let order = dependency_order(&items).unwrap();
        assert_eq!(order.len(), items.len());
        for (position, id) in order.iter().enumerate() {
            let item = items.iter().find(|candidate| &candidate.id == id).unwrap();
            for dependency in &item.depends_on {
                let dependency_position = order
                    .iter()
                    .position(|candidate| candidate == dependency)
                    .unwrap();
                assert!(
                    dependency_position < position,
                    "{dependency} must come before {id}"
                );
            }
        }
        let ready = ready_items(&items);
        for item in &items {
            let blocked = item.depends_on.iter().any(|dependency| {
                items.iter().any(|candidate| {
                    &candidate.id == dependency && candidate.status != TodoStatus::Completed
                })
            });
            let is_ready = ready.iter().any(|candidate| candidate.id == item.id);
            assert_eq!(
                is_ready,
                item.status != TodoStatus::Completed && !blocked,
                "readiness mismatch for {}",
                item.id
            );
        }
        assert_eq!(ordered_items(&items).len(), items.len());
    }
}

#[test]
fn cycles_self_dependencies_and_unknown_ids_are_rejected() {
    let mut rng = Rng(0xfeed_face_dead_beef);
    for _ in 0..100 {
        let mut items = random_dag(&mut rng);
        let count = items.len();
        if count < 2 {
            continue;
        }
        let last = count - 1;
        let missing: Vec<String> = items[last].depends_on.iter().cloned().collect();
        items[last].depends_on.push("t0".to_string());
        items[0].depends_on.push(format!("t{last}"));
        let cycle = validate_dependencies(&items);
        assert!(cycle.is_err(), "cycle was accepted");
        let mut self_dep = items.clone();
        let id = self_dep[last].id.clone();
        self_dep[last].depends_on = vec![id];
        assert!(validate_dependencies(&self_dep).is_err());
        let mut unknown = items.clone();
        unknown[0].depends_on = vec![format!("missing-{}", rng.next())];
        assert!(validate_dependencies(&unknown).is_err());
        let _ = missing;
    }
}

#[test]
fn duplicate_ids_are_rejected_without_hanging() {
    let items = vec![
        TodoItem {
            id: "a".to_string(),
            content: "first".to_string(),
            status: TodoStatus::Pending,
            depends_on: Vec::new(),
        },
        TodoItem {
            id: "a".to_string(),
            content: "second".to_string(),
            status: TodoStatus::Pending,
            depends_on: Vec::new(),
        },
    ];
    assert!(validate_dependencies(&items).is_err());
    assert!(dependency_order(&items).is_err());
}
