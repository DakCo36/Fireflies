package usage_test

import (
	"context"
	"math"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"gitlab.com/wonjaek36/fireflies/agency/internal/usage"
)

func TestStatusLineReaderReadsClaudeRateLimits(t *testing.T) {
	path := filepath.Join(t.TempDir(), "claude.json")
	payload := `{
		"rate_limits": {
			"five_hour": {"used_percentage": 38.5, "resets_at": 1786903200},
			"seven_day": {"used_percentage": 61, "resets_at": 1787508000}
		}
	}`
	if err := os.WriteFile(path, []byte(payload), 0o600); err != nil {
		t.Fatal(err)
	}

	snapshot, err := usage.NewStatusLineReader("claude", path).Read(context.Background())
	if err != nil {
		t.Fatalf("Read() error = %v", err)
	}
	if snapshot.AgentID != "claude" || snapshot.UpdatedAt.IsZero() {
		t.Fatalf("snapshot = %#v", snapshot)
	}
	if len(snapshot.Limits) != 1 || snapshot.Limits[0].ID != "claude" || snapshot.Limits[0].Name != "All Models" {
		t.Fatalf("limits = %#v", snapshot.Limits)
	}
	windows := snapshot.Limits[0].Windows
	if len(windows) != 2 {
		t.Fatalf("windows = %#v", windows)
	}
	if windows[0].Duration != 5*time.Hour || windows[0].UsedPercent != 38.5 || windows[0].ResetsAt.Unix() != 1786903200 {
		t.Fatalf("five-hour window = %#v", windows[0])
	}
	if windows[1].Duration != 7*24*time.Hour || windows[1].UsedPercent != 61 || windows[1].ResetsAt.Unix() != 1787508000 {
		t.Fatalf("weekly window = %#v", windows[1])
	}
}

func TestCollectStatusLineWritesPrivateReadableCache(t *testing.T) {
	path := filepath.Join(t.TempDir(), "nested", "claude.json")
	payload := `{"rate_limits":{"five_hour":{"used_percentage":25,"resets_at":1786903200}}}`

	if err := usage.CollectStatusLine("claude", path, strings.NewReader(payload)); err != nil {
		t.Fatalf("CollectStatusLine() error = %v", err)
	}
	metadata, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if permissions := metadata.Mode().Perm(); permissions != 0o600 {
		t.Fatalf("cache permissions = %o", permissions)
	}
	if _, err := usage.NewStatusLineReader("claude", path).Read(context.Background()); err != nil {
		t.Fatalf("read collected cache: %v", err)
	}
}

func TestCollectStatusLineKeepsLastQuotaWhenPayloadHasNoUsage(t *testing.T) {
	path := filepath.Join(t.TempDir(), "claude.json")
	withQuota := `{"rate_limits":{"five_hour":{"used_percentage":25,"resets_at":1786903200}}}`
	if err := usage.CollectStatusLine("claude", path, strings.NewReader(withQuota)); err != nil {
		t.Fatal(err)
	}
	if err := usage.CollectStatusLine("claude", path, strings.NewReader(`{"model":{"id":"claude-opus"}}`)); err != nil {
		t.Fatalf("CollectStatusLine() without usage error = %v", err)
	}

	snapshot, err := usage.NewStatusLineReader("claude", path).Read(context.Background())
	if err != nil {
		t.Fatalf("Read() error = %v", err)
	}
	if got := snapshot.Limits[0].Windows[0].UsedPercent; got != 25 {
		t.Fatalf("used percent = %v, want previous 25", got)
	}
}

func TestManagerReadsDefaultClaudeStatusLineCache(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	path, err := usage.DefaultStatusLineCachePath("claude")
	if err != nil {
		t.Fatal(err)
	}
	payload := `{"rate_limits":{"five_hour":{"used_percentage":25,"resets_at":1786903200}}}`
	if err := usage.CollectStatusLine("claude", path, strings.NewReader(payload)); err != nil {
		t.Fatal(err)
	}

	snapshot, err := usage.NewManager().Read(context.Background(), "claude")
	if err != nil {
		t.Fatalf("Read() error = %v", err)
	}
	if snapshot.AgentID != "claude" || len(snapshot.Limits) != 1 {
		t.Fatalf("snapshot = %#v", snapshot)
	}
}

func TestStatusLineReaderExplainsMissingInitialCache(t *testing.T) {
	path := filepath.Join(t.TempDir(), "missing", "antigravity.json")

	_, err := usage.NewStatusLineReader("antigravity", path).Read(context.Background())
	if err == nil || !strings.Contains(err.Error(), "use Antigravity once, then refresh") {
		t.Fatalf("Read() error = %v", err)
	}
	if strings.Contains(err.Error(), "no such file or directory") {
		t.Fatalf("Read() exposes filesystem error = %v", err)
	}
}

func TestStatusLineReaderReadsAntigravityModelQuotas(t *testing.T) {
	path := filepath.Join(t.TempDir(), "antigravity.json")
	payload := `{
		"email": "wonjae.kim@bucketplace.net",
		"plan_tier": "Pro",
		"quota": {
			"gemini-5h": {"remaining_fraction": 0.9989, "reset_time": "2026-08-16T17:00:00Z"},
			"gemini-weekly": {"remaining_fraction": 0.9378, "reset_time": "2026-08-23T12:00:00Z"},
			"3p-5h": {"remaining_fraction": 0.75, "reset_time": "2026-08-16T17:00:00Z"},
			"3p-weekly": {"remaining_fraction": 0.8, "reset_time": "2026-08-23T12:00:00Z"}
		}
	}`
	if err := os.WriteFile(path, []byte(payload), 0o600); err != nil {
		t.Fatal(err)
	}

	snapshot, err := usage.NewStatusLineReader("antigravity", path).Read(context.Background())
	if err != nil {
		t.Fatalf("Read() error = %v", err)
	}
	if snapshot.AccountEmail != "wonjae.kim@bucketplace.net" || snapshot.AccountPlan != "Pro" {
		t.Fatalf("account = %#v", snapshot)
	}
	if len(snapshot.Limits) != 2 {
		t.Fatalf("limits = %#v", snapshot.Limits)
	}
	if snapshot.Limits[0].ID != "gemini" || snapshot.Limits[0].Name != "Gemini Models" || len(snapshot.Limits[0].Windows) != 2 {
		t.Fatalf("first limit = %#v", snapshot.Limits[0])
	}
	if snapshot.Limits[0].Windows[0].Duration != 5*time.Hour || math.Abs(snapshot.Limits[0].Windows[0].UsedPercent-0.11) > 0.000001 {
		t.Fatalf("Gemini 5h window = %#v", snapshot.Limits[0].Windows[0])
	}
	if snapshot.Limits[0].Windows[1].Duration != 7*24*time.Hour || math.Abs(snapshot.Limits[0].Windows[1].UsedPercent-6.22) > 0.000001 {
		t.Fatalf("Gemini weekly window = %#v", snapshot.Limits[0].Windows[1])
	}
	if snapshot.Limits[1].ID != "3p" || snapshot.Limits[1].Name != "Third-party Models" || len(snapshot.Limits[1].Windows) != 2 {
		t.Fatalf("second limit = %#v", snapshot.Limits[1])
	}
}

func TestStatusLineReaderUsesAntigravityResetDuration(t *testing.T) {
	path := filepath.Join(t.TempDir(), "antigravity.json")
	payload := `{"quota":{"gemini-weekly":{"remaining_fraction":0.5,"reset_in_seconds":120}}}`
	if err := os.WriteFile(path, []byte(payload), 0o600); err != nil {
		t.Fatal(err)
	}
	updatedAt := time.Date(2026, 8, 16, 12, 0, 0, 0, time.UTC)
	if err := os.Chtimes(path, updatedAt, updatedAt); err != nil {
		t.Fatal(err)
	}

	snapshot, err := usage.NewStatusLineReader("antigravity", path).Read(context.Background())
	if err != nil {
		t.Fatalf("Read() error = %v", err)
	}
	reset := snapshot.Limits[0].Windows[0].ResetsAt
	if want := updatedAt.Add(2 * time.Minute); !reset.Equal(want) {
		t.Fatalf("reset = %s, want %s", reset, want)
	}
}
