package usage

import (
	"context"
	"encoding/json"
	"io"
	"testing"
	"time"
)

func TestReadResponseStopsBlockedDecodeWhenContextExpires(t *testing.T) {
	reader, writer := io.Pipe()
	defer writer.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	started := time.Now()

	_, err := readResponse(ctx, json.NewDecoder(reader), reader, rateLimitsRequestID)
	if err == nil {
		t.Fatal("readResponse() error = nil")
	}
	if elapsed := time.Since(started); elapsed > time.Second {
		t.Fatalf("readResponse() took %s after context expired", elapsed)
	}
}
