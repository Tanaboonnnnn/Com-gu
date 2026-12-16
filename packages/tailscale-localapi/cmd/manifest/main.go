// This build-only tool writes an RT_MANIFEST COFF resource object from the
// checked-in XML, or verifies that exact resource in our built executable.
package main

import (
	"bytes"
	"crypto/sha256"
	_ "embed"
	"fmt"
	"os"

	"github.com/tc-hib/winres"
)

//go:embed application.manifest
var manifest []byte

func run() error {
	if len(os.Args) != 4 {
		return fmt.Errorf("expected object|verify, amd64|arm64 and an output path")
	}
	arch := winres.Arch(os.Args[2])
	if arch != winres.ArchAMD64 && arch != winres.ArchARM64 {
		return fmt.Errorf("unexpected manifest target")
	}
	switch os.Args[1] {
	case "object":
		var rs winres.ResourceSet
		if err := rs.Set(winres.RT_MANIFEST, winres.ID(1), winres.LCIDDefault, manifest); err != nil {
			return err
		}
		var object bytes.Buffer
		if err := rs.WriteObject(&object, arch); err != nil {
			return err
		}
		return os.WriteFile(os.Args[3], object.Bytes(), 0644)
	case "verify":
		exe, err := os.Open(os.Args[3])
		if err != nil {
			return err
		}
		defer exe.Close()
		rs, err := winres.LoadFromEXESingleType(exe, winres.RT_MANIFEST)
		if err != nil {
			return err
		}
		if rs.Count() != 1 || !bytes.Equal(rs.Get(winres.RT_MANIFEST, winres.ID(1), winres.LCIDDefault), manifest) {
			return fmt.Errorf("embedded helper manifest is not the pinned asInvoker resource")
		}
		fmt.Printf("%x\n", sha256.Sum256(manifest))
		return nil
	default:
		return fmt.Errorf("unexpected manifest operation")
	}
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
