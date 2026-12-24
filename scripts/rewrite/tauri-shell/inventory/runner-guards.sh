# Sourced by the lock-only inventory runner. These guards never invoke Cargo.
deny_cargo_config_dir() {
  local dir=$1 path
  if [[ -L "$dir" ]]; then
    echo 'Unexpected Cargo configuration directory symlink; refusing to fetch.' >&2
    return 1
  fi
  for path in "$dir/config" "$dir/config.toml"; do
    if [[ -e "$path" || -L "$path" ]]; then
      echo 'Unexpected Cargo configuration; refusing to fetch.' >&2
      return 1
    fi
  done
}

verify_adopted_inputs() {
  python3 -I "$1" --check-lock --lock "$2" --manifest "$3"
}
