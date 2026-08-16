package usage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"sort"
	"strings"
	"sync"
	"time"
)

const (
	appVersion          = "0.0.1"
	defaultReadTimeout  = 5 * time.Second
	commandCleanupDelay = 500 * time.Millisecond
	initializeRequestID = 0
	accountRequestID    = 1
	rateLimitsRequestID = 2
)

var ErrUnavailable = errors.New("usage unavailable")

type Reader interface {
	Read(context.Context, string) (Snapshot, error)
}

type Snapshot struct {
	AgentID      string
	AccountEmail string
	AccountPlan  string
	UpdatedAt    time.Time
	Limits       []Limit
}

type Limit struct {
	ID      string
	Name    string
	Windows []Window
}

type Window struct {
	Kind        string
	UsedPercent float64
	Duration    time.Duration
	ResetsAt    time.Time
}

type source interface {
	Read(context.Context) (Snapshot, error)
}

type Manager struct {
	sources map[string]source
}

func NewManager() *Manager {
	return &Manager{sources: map[string]source{
		"antigravity": NewStatusLineReader("antigravity", ""),
		"claude":      NewStatusLineReader("claude", ""),
		"codex":       NewCodexReader("codex"),
	}}
}

func (manager *Manager) Read(ctx context.Context, agentID string) (Snapshot, error) {
	provider, ok := manager.sources[strings.ToLower(agentID)]
	if !ok {
		return Snapshot{}, fmt.Errorf("%w: %s does not expose a supported quota source", ErrUnavailable, agentID)
	}
	ctx, cancel := context.WithTimeout(ctx, defaultReadTimeout)
	defer cancel()
	snapshot, err := provider.Read(ctx)
	if err != nil {
		return Snapshot{}, fmt.Errorf("%w: %v", ErrUnavailable, err)
	}
	snapshot.AgentID = strings.ToLower(agentID)
	return snapshot, nil
}

type CodexReader struct {
	command string
}

func NewCodexReader(command string) *CodexReader {
	return &CodexReader{command: command}
}

func (reader *CodexReader) Read(ctx context.Context) (Snapshot, error) {
	command := exec.CommandContext(ctx, reader.command, "app-server")
	configureProcess(command)
	command.WaitDelay = commandCleanupDelay
	stdin, err := command.StdinPipe()
	if err != nil {
		return Snapshot{}, fmt.Errorf("open Codex stdin: %w", err)
	}
	stdout, err := command.StdoutPipe()
	if err != nil {
		return Snapshot{}, fmt.Errorf("open Codex stdout: %w", err)
	}
	var stderr synchronizedBuffer
	command.Stderr = &stderr
	if err := command.Start(); err != nil {
		return Snapshot{}, fmt.Errorf("start Codex app server: %w", err)
	}
	defer stopCommand(command, stdin, stdout)

	encoder := json.NewEncoder(stdin)
	decoder := json.NewDecoder(stdout)
	if err := encoder.Encode(rpcRequest{
		Method: "initialize",
		ID:     initializeRequestID,
		Params: initializeParams{ClientInfo: clientInfo{Name: "agency", Title: "Agency", Version: appVersion}},
	}); err != nil {
		return Snapshot{}, fmt.Errorf("initialize Codex app server: %w", err)
	}
	if _, err := readResponse(ctx, decoder, stdout, initializeRequestID); err != nil {
		return Snapshot{}, commandError("initialize Codex app server", err, stderr.String())
	}
	if err := encoder.Encode(rpcNotification{Method: "initialized"}); err != nil {
		return Snapshot{}, fmt.Errorf("confirm Codex initialization: %w", err)
	}
	if err := encoder.Encode(rpcRequest{
		Method: "account/read",
		ID:     accountRequestID,
		Params: accountReadParams{RefreshToken: false},
	}); err != nil {
		return Snapshot{}, fmt.Errorf("request Codex account: %w", err)
	}
	accountResult, err := readResponse(ctx, decoder, stdout, accountRequestID)
	if err != nil {
		return Snapshot{}, commandError("read Codex account", err, stderr.String())
	}
	var account accountResponse
	if err := json.Unmarshal(accountResult, &account); err != nil {
		return Snapshot{}, fmt.Errorf("decode Codex account: %w", err)
	}
	if err := encoder.Encode(rpcRequest{Method: "account/rateLimits/read", ID: rateLimitsRequestID, Params: struct{}{}}); err != nil {
		return Snapshot{}, fmt.Errorf("request Codex rate limits: %w", err)
	}
	result, err := readResponse(ctx, decoder, stdout, rateLimitsRequestID)
	if err != nil {
		return Snapshot{}, commandError("read Codex rate limits", err, stderr.String())
	}
	var response rateLimitsResponse
	if err := json.Unmarshal(result, &response); err != nil {
		return Snapshot{}, fmt.Errorf("decode Codex rate limits: %w", err)
	}
	snapshot := mapCodexSnapshot(response)
	if account.Account != nil {
		snapshot.AccountEmail = account.Account.Email
		snapshot.AccountPlan = account.Account.PlanType
	}
	return snapshot, nil
}

type synchronizedBuffer struct {
	mutex sync.Mutex
	value bytes.Buffer
}

func (buffer *synchronizedBuffer) Write(value []byte) (int, error) {
	buffer.mutex.Lock()
	defer buffer.mutex.Unlock()
	return buffer.value.Write(value)
}

func (buffer *synchronizedBuffer) String() string {
	buffer.mutex.Lock()
	defer buffer.mutex.Unlock()
	return buffer.value.String()
}

func stopCommand(command *exec.Cmd, streams ...io.Closer) {
	for _, stream := range streams {
		_ = stream.Close()
	}
	terminateProcess(command)
	waited := make(chan struct{})
	go func() {
		_ = command.Wait()
		close(waited)
	}()
	select {
	case <-waited:
	case <-time.After(commandCleanupDelay):
	}
}

type rpcRequest struct {
	Method string `json:"method"`
	ID     int    `json:"id"`
	Params any    `json:"params"`
}

type rpcNotification struct {
	Method string `json:"method"`
}

type initializeParams struct {
	ClientInfo clientInfo `json:"clientInfo"`
}

type accountReadParams struct {
	RefreshToken bool `json:"refreshToken"`
}

type accountResponse struct {
	Account *account `json:"account"`
}

type account struct {
	Email    string `json:"email"`
	PlanType string `json:"planType"`
}

type clientInfo struct {
	Name    string `json:"name"`
	Title   string `json:"title"`
	Version string `json:"version"`
}

type rpcResponse struct {
	ID     *int            `json:"id"`
	Result json.RawMessage `json:"result"`
	Error  *rpcError       `json:"error"`
}

type rpcError struct {
	Code    int    `json:"code"`
	Message string `json:"message"`
}

type responseResult struct {
	value json.RawMessage
	err   error
}

func readResponse(ctx context.Context, decoder *json.Decoder, stream io.Closer, requestID int) (json.RawMessage, error) {
	result := make(chan responseResult, 1)
	go func() {
		value, err := decodeResponse(decoder, requestID)
		result <- responseResult{value: value, err: err}
	}()
	select {
	case response := <-result:
		return response.value, response.err
	case <-ctx.Done():
		_ = stream.Close()
		return nil, ctx.Err()
	}
}

func decodeResponse(decoder *json.Decoder, requestID int) (json.RawMessage, error) {
	for {
		var response rpcResponse
		if err := decoder.Decode(&response); err != nil {
			if errors.Is(err, io.EOF) {
				return nil, errors.New("Codex app server closed before responding")
			}
			return nil, err
		}
		if response.ID == nil || *response.ID != requestID {
			continue
		}
		if response.Error != nil {
			return nil, fmt.Errorf("Codex RPC %d: %s", response.Error.Code, response.Error.Message)
		}
		return response.Result, nil
	}
}

func commandError(operation string, err error, stderr string) error {
	detail := strings.TrimSpace(stderr)
	if detail == "" {
		return fmt.Errorf("%s: %w", operation, err)
	}
	return fmt.Errorf("%s: %w: %s", operation, err, detail)
}

type rateLimitsResponse struct {
	RateLimits          *rateLimitSnapshot           `json:"rateLimits"`
	RateLimitsByLimitID map[string]rateLimitSnapshot `json:"rateLimitsByLimitId"`
}

type rateLimitSnapshot struct {
	LimitID   string           `json:"limitId"`
	LimitName string           `json:"limitName"`
	Primary   *rateLimitWindow `json:"primary"`
	Secondary *rateLimitWindow `json:"secondary"`
}

type rateLimitWindow struct {
	UsedPercent        float64 `json:"usedPercent"`
	WindowDurationMins int64   `json:"windowDurationMins"`
	ResetsAt           int64   `json:"resetsAt"`
}

func mapCodexSnapshot(response rateLimitsResponse) Snapshot {
	limits := make([]Limit, 0, len(response.RateLimitsByLimitID))
	if len(response.RateLimitsByLimitID) > 0 {
		for _, value := range response.RateLimitsByLimitID {
			limits = append(limits, mapCodexLimit(value))
		}
	} else if response.RateLimits != nil {
		limits = append(limits, mapCodexLimit(*response.RateLimits))
	}
	sort.Slice(limits, func(left, right int) bool {
		leftName := strings.ToLower(limitDisplayName(limits[left]))
		rightName := strings.ToLower(limitDisplayName(limits[right]))
		if leftName == rightName {
			return limits[left].ID < limits[right].ID
		}
		return leftName < rightName
	})
	return Snapshot{AgentID: "codex", Limits: limits}
}

func mapCodexLimit(snapshot rateLimitSnapshot) Limit {
	limit := Limit{ID: snapshot.LimitID, Name: snapshot.LimitName}
	if snapshot.Primary != nil {
		limit.Windows = append(limit.Windows, mapCodexWindow("Primary", *snapshot.Primary))
	}
	if snapshot.Secondary != nil {
		limit.Windows = append(limit.Windows, mapCodexWindow("Secondary", *snapshot.Secondary))
	}
	return limit
}

func mapCodexWindow(kind string, window rateLimitWindow) Window {
	return Window{
		Kind:        kind,
		UsedPercent: window.UsedPercent,
		Duration:    time.Duration(window.WindowDurationMins) * time.Minute,
		ResetsAt:    unixTime(window.ResetsAt),
	}
}

func unixTime(seconds int64) time.Time {
	if seconds <= 0 {
		return time.Time{}
	}
	return time.Unix(seconds, 0)
}

func limitDisplayName(limit Limit) string {
	if limit.Name != "" {
		return limit.Name
	}
	return limit.ID
}
