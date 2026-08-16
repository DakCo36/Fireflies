package usage_test

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"gitlab.com/wonjaek36/fireflies/agency/internal/usage"
)

func TestCodexReaderReadsRateLimitBucketsFromAppServer(t *testing.T) {
	command := fakeAppServerWithAccount(t, "wonjae.kim@bucketplace.net", `{"id":2,"result":{"rateLimits":{"limitId":"legacy"},"rateLimitsByLimitId":{"codex":{"limitId":"codex","limitName":"General","planType":"pro","primary":{"usedPercent":27,"windowDurationMins":300,"resetsAt":1786903200},"secondary":{"usedPercent":59,"windowDurationMins":10080,"resetsAt":1787508000}},"spark":{"limitId":"spark","limitName":"Spark","primary":{"usedPercent":8,"windowDurationMins":300,"resetsAt":1786903200}}}}}`)

	snapshot, err := usage.NewCodexReader(command).Read(context.Background())
	if err != nil {
		t.Fatalf("Read() error = %v", err)
	}
	if len(snapshot.Limits) != 2 {
		t.Fatalf("limits = %#v", snapshot.Limits)
	}
	if snapshot.AccountEmail != "wonjae.kim@bucketplace.net" {
		t.Fatalf("account email = %q", snapshot.AccountEmail)
	}
	if snapshot.AccountPlan != "pro" {
		t.Fatalf("account plan = %q", snapshot.AccountPlan)
	}
	general := snapshot.Limits[0]
	if general.ID != "codex" || general.Name != "General" {
		t.Fatalf("general limit = %#v", general)
	}
	if len(general.Windows) != 2 {
		t.Fatalf("general windows = %#v", general.Windows)
	}
	if general.Windows[0].UsedPercent != 27 || general.Windows[0].Duration != 5*time.Hour {
		t.Fatalf("primary window = %#v", general.Windows[0])
	}
	if got := general.Windows[0].ResetsAt.Unix(); got != 1786903200 {
		t.Fatalf("reset timestamp = %d", got)
	}
	if snapshot.Limits[1].Name != "Spark" {
		t.Fatalf("second limit = %#v", snapshot.Limits[1])
	}
}

func fakeAppServerWithAccount(t *testing.T, email, response string) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "codex")
	script := "#!/bin/sh\n" +
		"IFS= read -r initialize\n" +
		"printf '%s\\n' '{\"id\":0,\"result\":{}}'\n" +
		"IFS= read -r initialized\n" +
		"IFS= read -r account_request\n" +
		"printf '%s\\n' '{\"id\":1,\"result\":{\"account\":{\"type\":\"chatgpt\",\"email\":\"" + email + "\",\"planType\":\"pro\"}}}'\n" +
		"IFS= read -r rate_limits_request\n" +
		"printf '%s\\n' '" + response + "'\n"
	if err := os.WriteFile(path, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestManagerReportsUnsupportedAgentAsUnavailable(t *testing.T) {
	_, err := usage.NewManager().Read(context.Background(), "opencode")
	if !errors.Is(err, usage.ErrUnavailable) {
		t.Fatalf("Read() error = %v, want ErrUnavailable", err)
	}
}

func TestCodexReaderFallsBackToLegacyRateLimitsSnapshot(t *testing.T) {
	command := fakeAppServer(t, `{"id":2,"result":{"rateLimits":{"limitId":"codex","limitName":"General","primary":{"usedPercent":12,"windowDurationMins":300}}}}`)

	snapshot, err := usage.NewCodexReader(command).Read(context.Background())
	if err != nil {
		t.Fatalf("Read() error = %v", err)
	}
	if len(snapshot.Limits) != 1 || snapshot.Limits[0].ID != "codex" {
		t.Fatalf("limits = %#v", snapshot.Limits)
	}
}

func TestCodexReaderReturnsRPCError(t *testing.T) {
	command := fakeAppServer(t, `{"id":2,"error":{"code":-32600,"message":"account login required"}}`)

	_, err := usage.NewCodexReader(command).Read(context.Background())
	if err == nil || !strings.Contains(err.Error(), "account login required") {
		t.Fatalf("Read() error = %v", err)
	}
}

func TestCodexReaderStopsWaitingWhenContextExpires(t *testing.T) {
	path := filepath.Join(t.TempDir(), "codex")
	script := "#!/bin/sh\n" +
		"IFS= read -r initialize\n" +
		"printf '%s\\n' '{\"id\":0,\"result\":{}}'\n" +
		"IFS= read -r initialized\n" +
		"IFS= read -r account_request\n" +
		"printf '%s\\n' '{\"id\":1,\"result\":{\"account\":null}}'\n" +
		"IFS= read -r rate_limits_request\n" +
		"(trap '' HUP TERM; sleep 3) &\n" +
		"wait\n"
	if err := os.WriteFile(path, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	started := time.Now()

	_, err := usage.NewCodexReader(path).Read(ctx)
	if err == nil {
		t.Fatal("Read() error = nil")
	}
	if elapsed := time.Since(started); elapsed > time.Second {
		t.Fatalf("Read() took %s after context expired", elapsed)
	}
}

func fakeAppServer(t *testing.T, response string) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "codex")
	script := "#!/bin/sh\n" +
		"IFS= read -r initialize\n" +
		"printf '%s\\n' '{\"id\":0,\"result\":{}}'\n" +
		"IFS= read -r initialized\n" +
		"IFS= read -r account_request\n" +
		"printf '%s\\n' '{\"id\":1,\"result\":{\"account\":null}}'\n" +
		"IFS= read -r rate_limits_request\n" +
		"printf '%s\\n' '" + response + "'\n"
	if err := os.WriteFile(path, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	return path
}
