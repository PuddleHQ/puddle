// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn root() -> GuestPath {
    GuestPath::new("/workspace").unwrap()
}

#[test]
fn the_start_folder_or_the_root_is_where_terminals_land() {
    assert_eq!(start_path(&root(), None).as_str(), "/workspace");
    let sub = StartFolder::parse("web/src").unwrap();
    assert_eq!(
        start_path(&root(), Some(&sub)).as_str(),
        "/workspace/web/src"
    );
}

#[test]
fn the_file_has_one_place_per_workspace() {
    let id = WorkspaceId::new("shop").unwrap();
    assert_eq!(
        workspace_file_path(&root(), &id).unwrap().as_str(),
        "/workspace/.puddle/editor/shop.code-workspace"
    );
}
