package server

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"reflect"
	"testing"
	"time"

	"github.com/tenapato/kasane-mcp/internal/core"
)

// The shadow sees only generated fixtures, never a service request or a token.
func TestRustPackingShadow(t *testing.T) {
	bin := os.Getenv("KASANE_TEST_LOCAL_BIN")
	if bin == "" {
		t.Skip("set KASANE_TEST_LOCAL_BIN")
	}
	type sample struct {
		Notes    []core.Memory `json:"notes"`
		Profile  []core.Memory `json:"profile"`
		Required int           `json:"required"`
		Budget   int           `json:"budget"`
	}
	entries := func(count int, prefix string) []core.Memory {
		out := make([]core.Memory, count)
		for i := range out {
			out[i] = core.Memory{ID: fmt.Sprintf("%s%d", prefix, i), Title: "東京", Source: "répo/file", Content: "line\ne\u0301🙂"}
		}
		return out
	}
	var input bytes.Buffer
	var expected []taskResult
	encoder := json.NewEncoder(&input)
	for _, counts := range [][3]int{{0, 0, 0}, {0, 1, 0}, {1, 0, 0}, {2, 2, 0}, {2, 2, 1}, {3, 2, 2}, {51, 2, 1}} {
		notes, profile := entries(counts[0], "n"), entries(counts[1], "p")
		for budget := 0; budget <= 201; budget++ {
			n := budget
			if budget == 201 {
				n = 12000
			}
			if err := encoder.Encode(sample{notes, profile, counts[2], n}); err != nil {
				t.Fatal(err)
			}
			packed, matches := packTask(notes, profile, counts[2], n)
			if len(notes) > 50 && n == 12000 && (!packed.Truncated || len(matches) != 50) {
				t.Fatal("lost overflow")
			}
			expected = append(expected, taskResult{ContextResult: packed, Matches: matches})
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, "shadow-pack")
	cmd.Env = []string{}
	cmd.Dir = t.TempDir()
	cmd.Stdin = &input
	output, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	decoder := json.NewDecoder(bytes.NewReader(output))
	for i, want := range expected {
		var got taskResult
		if err := decoder.Decode(&got); err != nil {
			t.Fatal(i, err)
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("fixture %d differs: got %+v want %+v", i, got, want)
		}
	}
	if decoder.More() {
		t.Fatal("unexpected extra reply")
	}
	t.Logf("%d synthetic Go/Rust context fixtures agree", len(expected))
}
