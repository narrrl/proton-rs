"""Writes the crates in a Cargo.lock as a CycloneDX 1.6 SBOM.

Usage: sbom.py <Cargo.lock> <app name> <app version>

The list is the whole lock file, so it also has crates that only another
platform or a test uses. It holds no time and no random id: the same lock file
gives the same SBOM.
"""

import json
import sys
import tomllib


def purl(package):
    ref = f"pkg:cargo/{package['name']}@{package['version'].replace('+', '%2B')}"
    source = package.get("source", "")
    if source.startswith("git+"):
        return f"{ref}?vcs_url={source.replace('#', '%23').replace('&', '%26')}"
    return ref


def component(package):
    # A crate without a source is one of the app's own.
    entry = {
        "type": "library",
        "bom-ref": purl(package),
        "name": package["name"],
        "version": package["version"],
        "purl": purl(package),
    }
    if "checksum" in package:
        entry["hashes"] = [{"alg": "SHA-256", "content": package["checksum"]}]
    return entry


def resolve(dependency, packages):
    """The package a `dependencies` entry names: `name`, `name version` or
    `name version (source)`, as much as it takes to be unique."""
    name, _, rest = dependency.partition(" ")
    version, _, source = rest.partition(" ")
    found = [
        package
        for package in packages
        if package["name"] == name
        and version in ("", package["version"])
        and source.strip("()") in ("", package.get("source", "").split("#")[0])
    ]
    if len(found) != 1:
        raise SystemExit(f"{dependency!r} names {len(found)} packages")
    return found[0]


def main(lock_file, app, version):
    with open(lock_file, "rb") as file:
        packages = tomllib.load(file)["package"]
    app_ref = f"{app}@{version}"
    own = [purl(package) for package in packages if "source" not in package]
    dependencies = [{"ref": app_ref, "dependsOn": sorted(own)}]
    for package in packages:
        needs = {purl(resolve(d, packages)) for d in package.get("dependencies", [])}
        dependencies.append({"ref": purl(package), "dependsOn": sorted(needs)})
    json.dump(
        {
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "version": 1,
            "metadata": {
                "component": {
                    "type": "application",
                    "bom-ref": app_ref,
                    "name": app,
                    "version": version,
                }
            },
            "components": [component(package) for package in packages],
            "dependencies": dependencies,
        },
        sys.stdout,
        indent=1,
    )
    print()


if __name__ == "__main__":
    main(*sys.argv[1:])
