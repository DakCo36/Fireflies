package usage

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

const maxStatusLinePayloadSize = 1024 * 1024

var errStatusLineUsageMissing = errors.New("statusline usage missing")

type StatusLineReader struct {
	agentID string
	path    string
}

func NewStatusLineReader(agentID, path string) *StatusLineReader {
	return &StatusLineReader{agentID: agentID, path: path}
}

func DefaultStatusLineCachePath(agentID string) (string, error) {
	cacheDirectory, err := os.UserCacheDir()
	if err != nil {
		return "", fmt.Errorf("resolve user cache directory: %w", err)
	}
	return filepath.Join(cacheDirectory, "agency", "usage", agentID+".json"), nil
}

func CollectStatusLine(agentID, path string, input io.Reader) error {
	if agentID != "claude" && agentID != "antigravity" {
		return fmt.Errorf("unsupported statusline source %q", agentID)
	}
	payload, err := io.ReadAll(io.LimitReader(input, maxStatusLinePayloadSize+1))
	if err != nil {
		return fmt.Errorf("read %s statusline: %w", agentID, err)
	}
	if len(payload) > maxStatusLinePayloadSize {
		return fmt.Errorf("%s statusline exceeds %d bytes", agentID, maxStatusLinePayloadSize)
	}
	if !json.Valid(payload) {
		return fmt.Errorf("decode %s statusline: invalid JSON", agentID)
	}
	if _, err := mapStatusLine(agentID, payload, time.Now()); err != nil {
		if errors.Is(err, errStatusLineUsageMissing) {
			return nil
		}
		return err
	}
	directory := filepath.Dir(path)
	if err := os.MkdirAll(directory, 0o700); err != nil {
		return fmt.Errorf("create usage cache directory %s: %w", directory, err)
	}
	temporary, err := os.CreateTemp(directory, "."+agentID+"-*.tmp")
	if err != nil {
		return fmt.Errorf("create %s usage cache: %w", agentID, err)
	}
	temporaryPath := temporary.Name()
	defer os.Remove(temporaryPath)
	if err := temporary.Chmod(0o600); err != nil {
		_ = temporary.Close()
		return fmt.Errorf("secure %s usage cache: %w", agentID, err)
	}
	if _, err := temporary.Write(payload); err != nil {
		_ = temporary.Close()
		return fmt.Errorf("write %s usage cache: %w", agentID, err)
	}
	if err := temporary.Close(); err != nil {
		return fmt.Errorf("close %s usage cache: %w", agentID, err)
	}
	if err := os.Rename(temporaryPath, path); err != nil {
		return fmt.Errorf("replace %s usage cache: %w", agentID, err)
	}
	return nil
}

func (reader *StatusLineReader) Read(ctx context.Context) (Snapshot, error) {
	if err := ctx.Err(); err != nil {
		return Snapshot{}, err
	}
	path := reader.path
	if path == "" {
		var err error
		path, err = DefaultStatusLineCachePath(reader.agentID)
		if err != nil {
			return Snapshot{}, err
		}
	}
	payload, err := os.ReadFile(path)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return Snapshot{}, errors.New(statusLineSyncHint(reader.agentID))
		}
		return Snapshot{}, fmt.Errorf("read %s usage cache: %w", reader.agentID, err)
	}
	metadata, err := os.Stat(path)
	if err != nil {
		return Snapshot{}, fmt.Errorf("stat %s usage cache: %w", reader.agentID, err)
	}
	return mapStatusLine(reader.agentID, payload, metadata.ModTime())
}

func statusLineSyncHint(agentID string) string {
	if agentID == "claude" {
		return "run /usage in Claude once, then refresh"
	}
	return "use Antigravity once, then refresh"
}

func mapStatusLine(agentID string, payload []byte, updatedAt time.Time) (Snapshot, error) {
	switch agentID {
	case "claude":
		return mapClaudeStatusLine(payload, updatedAt)
	case "antigravity":
		return mapAntigravityStatusLine(payload, updatedAt)
	default:
		return Snapshot{}, fmt.Errorf("unsupported statusline source %q", agentID)
	}
}

type antigravityStatusLine struct {
	Email    string                                `json:"email"`
	PlanTier string                                `json:"plan_tier"`
	Quota    map[string]antigravityStatusLineQuota `json:"quota"`
}

type antigravityStatusLineQuota struct {
	RemainingFraction *float64 `json:"remaining_fraction"`
	ResetTime         string   `json:"reset_time"`
	ResetInSeconds    *int64   `json:"reset_in_seconds"`
}

func mapAntigravityStatusLine(payload []byte, updatedAt time.Time) (Snapshot, error) {
	var status antigravityStatusLine
	if err := json.Unmarshal(payload, &status); err != nil {
		return Snapshot{}, fmt.Errorf("decode Antigravity statusline: %w", err)
	}
	grouped := make(map[string]Limit, len(status.Quota))
	for id, quota := range status.Quota {
		if quota.RemainingFraction == nil {
			continue
		}
		reset, err := antigravityResetTime(quota, updatedAt)
		if err != nil {
			return Snapshot{}, fmt.Errorf("decode Antigravity quota %s: %w", id, err)
		}
		remaining := min(1, max(0, *quota.RemainingFraction))
		modelID, duration := splitAntigravityQuotaID(id)
		limit := grouped[modelID]
		limit.ID = modelID
		limit.Name = antigravityQuotaName(modelID)
		limit.Windows = append(limit.Windows, Window{
			Kind:        "Quota",
			UsedPercent: (1 - remaining) * 100,
			Duration:    duration,
			ResetsAt:    reset,
		})
		grouped[modelID] = limit
	}
	if len(grouped) == 0 {
		return Snapshot{}, fmt.Errorf("%w: Antigravity statusline does not include quotas", errStatusLineUsageMissing)
	}
	limits := make([]Limit, 0, len(grouped))
	for _, limit := range grouped {
		sort.Slice(limit.Windows, func(left, right int) bool {
			return limit.Windows[left].Duration < limit.Windows[right].Duration
		})
		limits = append(limits, limit)
	}
	sort.Slice(limits, func(left, right int) bool {
		return limits[left].Name < limits[right].Name
	})
	return Snapshot{
		AgentID:      "antigravity",
		AccountEmail: status.Email,
		AccountPlan:  status.PlanTier,
		UpdatedAt:    updatedAt,
		Limits:       limits,
	}, nil
}

func antigravityResetTime(quota antigravityStatusLineQuota, updatedAt time.Time) (time.Time, error) {
	if quota.ResetTime != "" {
		return parseStatusLineTime(quota.ResetTime)
	}
	if quota.ResetInSeconds == nil {
		return time.Time{}, nil
	}
	if *quota.ResetInSeconds < 0 {
		return time.Time{}, errors.New("negative reset duration")
	}
	return updatedAt.Add(time.Duration(*quota.ResetInSeconds) * time.Second), nil
}

func parseStatusLineTime(value string) (time.Time, error) {
	if value == "" {
		return time.Time{}, nil
	}
	parsed, err := time.Parse(time.RFC3339, value)
	if err != nil {
		return time.Time{}, err
	}
	return parsed, nil
}

func splitAntigravityQuotaID(id string) (string, time.Duration) {
	lowerID := strings.ToLower(id)
	switch {
	case strings.HasSuffix(lowerID, "-weekly"):
		return id[:len(id)-len("-weekly")], 7 * 24 * time.Hour
	case strings.HasSuffix(lowerID, "-5h"):
		return id[:len(id)-len("-5h")], 5 * time.Hour
	default:
		return id, 0
	}
}

func antigravityQuotaName(id string) string {
	switch strings.ToLower(id) {
	case "gemini":
		return "Gemini Models"
	case "3p":
		return "Third-party Models"
	default:
		return id
	}
}

type claudeStatusLine struct {
	RateLimits struct {
		FiveHour *statusLineRateLimit `json:"five_hour"`
		SevenDay *statusLineRateLimit `json:"seven_day"`
	} `json:"rate_limits"`
}

type statusLineRateLimit struct {
	UsedPercentage float64 `json:"used_percentage"`
	ResetsAt       int64   `json:"resets_at"`
}

func mapClaudeStatusLine(payload []byte, updatedAt time.Time) (Snapshot, error) {
	var status claudeStatusLine
	if err := json.Unmarshal(payload, &status); err != nil {
		return Snapshot{}, fmt.Errorf("decode Claude statusline: %w", err)
	}
	windows := make([]Window, 0, 2)
	if status.RateLimits.FiveHour != nil {
		windows = append(windows, mapStatusLineWindow("Primary", 5*time.Hour, *status.RateLimits.FiveHour))
	}
	if status.RateLimits.SevenDay != nil {
		windows = append(windows, mapStatusLineWindow("Secondary", 7*24*time.Hour, *status.RateLimits.SevenDay))
	}
	if len(windows) == 0 {
		return Snapshot{}, fmt.Errorf("%w: Claude statusline does not include rate limits", errStatusLineUsageMissing)
	}
	return Snapshot{
		AgentID:   "claude",
		UpdatedAt: updatedAt,
		Limits:    []Limit{{ID: "claude", Name: "All Models", Windows: windows}},
	}, nil
}

func mapStatusLineWindow(kind string, duration time.Duration, limit statusLineRateLimit) Window {
	usedPercent := min(100, max(0, limit.UsedPercentage))
	return Window{
		Kind:        kind,
		UsedPercent: usedPercent,
		Duration:    duration,
		ResetsAt:    unixTime(limit.ResetsAt),
	}
}
