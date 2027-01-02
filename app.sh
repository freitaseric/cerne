#!/usr/bin/env bash
# Make your own applications for Cerne.
#
# ./app.sh new <id>       create one in apps/<id>, from a small example
# ./app.sh run <id>       try it in a window on this computer
# ./app.sh dev <id>       the same, and reload it whenever the code changes
# ./app.sh test <id>      run its tests on this computer
# ./app.sh package <id>   make the package build/<id>-<version>.cerne, and with
#                         it build/<id>.iso. Insert that into the CD drive of a
#                         virtual machine running Cerne: Files shows the package.
#                         It is signed with your key, ~/.config/cerne/publisher.key
#                         or the file $CERNE_KEY, which is made on first use.
#                         A folder after the id takes the place of build
set -euo pipefail
cd "$(dirname "$0")"

command=${1:-} id=${2:-}
host() { ${RUSTC:-rustc} -vV | sed -n 's/^host: //p'; }
usage() { sed -n '2,13p' "$0"; exit 2; }
[ -n "$id" ] || usage
[[ $id =~ ^[a-z][a-z0-9-]{0,31}$ ]] || { echo "The id may have lower-case letters, digits and dashes."; exit 2; }
[ "$command" = new ] || [ -d "apps/$id" ] || { echo "There is no apps/$id. Create it: ./app.sh new $id"; exit 1; }

case "$command" in
new)
    [ ! -e "apps/$id" ] || { echo "apps/$id exists already."; exit 1; }
    mkdir -p "apps/$id/src"
    cp apps/tarefas/build.rs "apps/$id/"
    cat > "apps/$id/Cargo.toml" <<TOML
[package]
name = "$id"
version = "0.1.0"
edition = "2021"

[dependencies]
seiva = { path = "../../seiva" }
TOML
    cat > "apps/$id/cerne.txt" <<TXT
# What the installer shows. The id must be the same as in src/main.rs.
id = $id
name = $id
version = 0.1.0
publisher =
summary =
# A file license.txt next to this one is shown before installing, and has to
# be accepted.
TXT
    cat > "apps/$id/src/main.rs" <<RUST
#![cfg_attr(target_os = "none", no_std, no_main)]
use seiva::prelude::*;

seiva::app! { id: "$id", title: "$id", size: (320, 160), content: content }

fn content(ui: &mut Ui) {
    let clicks = ui.saved("clicks", || 0);
    ui.column(Modifier::new().padding(16).gap(12), |ui| {
        ui.title("Olá!");
        ui.text(format!("Cliques: {}", clicks.get()));
        ui.row(Modifier::new().gap(8), |ui| {
            ui.button("Somar", move || clicks.update(|c| *c += 1));
            ui.outlined_button("Zerar", move || clicks.set(0));
        });
    });
}
RUST
    echo "Created apps/$id. Edit apps/$id/src/main.rs, then: ./app.sh run $id" ;;
run)
    ${CARGO:-cargo} run -p "$id" --target "$(host)" ;;
dev)
    target=$(host)
    build() { ${CARGO:-cargo} build -p "$id" --target "$target"; }
    build
    mkdir -p build
    stamp=build/dev-$id.stamp
    touch "$stamp"
    SEIVA_DEV=1 "${CARGO_TARGET_DIR:-target}/$target/debug/$id" &
    window=$!
    trap 'kill $window 2> /dev/null || true; rm -f "$stamp"' EXIT
    while kill -0 $window 2> /dev/null; do
        if [ -n "$(find "apps/$id/src" seiva/src canvas/src -name '*.rs' -newer "$stamp" -print)" ]; then
            touch "$stamp"
            build || echo "Still running the last version that built."
        fi
        sleep 0.3
    done ;;
test)
    ${CARGO:-cargo} test --bins --tests -p "$id" --target "$(host)" ;;
package)
    ${CARGO:-cargo} build --release -p "$id" ${CARGO_FLAGS:-}
    mkdir -p "${3:-build}"
    ${CARGO:-cargo} run -q --release -p pack --target "$(host)" -- \
        "apps/$id" "target/x86_64-unknown-none/release/$id" "${3:-build}" ;;
*) usage ;;
esac
