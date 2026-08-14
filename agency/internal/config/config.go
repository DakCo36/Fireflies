package config

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"go.yaml.in/yaml/v3"
)

var sourceNamePattern = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)

type NamedPath struct {
	Name string
	Path string
}

type Agent struct {
	ID              string
	Name            string
	SkillPath       string
	InstructionPath string
}

type Config struct {
	InstructionSources []NamedPath
	SkillSources       []NamedPath
	Agents             []Agent
}

type fileConfig struct {
	Instructions []sourceConfig `yaml:"instructions"`
	Skills       []sourceConfig `yaml:"skills"`
	Agents       []string       `yaml:"agents"`
}

type sourceConfig struct {
	Name string `yaml:"name"`
	Path string `yaml:"path"`
}

type agentDefinition struct {
	name            string
	skillPath       string
	instructionPath string
}

var supportedAgents = map[string]agentDefinition{
	"claude": {
		name:            "Claude",
		skillPath:       ".claude/skills",
		instructionPath: ".claude/CLAUDE.md",
	},
	"codex": {
		name:            "Codex",
		skillPath:       ".codex/skills",
		instructionPath: ".codex/AGENTS.md",
	},
	"antigravity": {
		name:            "Antigravity",
		skillPath:       ".gemini/config/skills",
		instructionPath: ".gemini/GEMINI.md",
	},
	"opencode": {
		name:            "OpenCode",
		skillPath:       ".config/opencode/skills",
		instructionPath: ".config/opencode/AGENTS.md",
	},
	"pi": {
		name:            "Pi",
		skillPath:       ".pi/agent/skills",
		instructionPath: ".pi/agent/AGENTS.md",
	},
}

func DefaultPath() (string, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return "", fmt.Errorf("resolve user home: %w", err)
	}
	return filepath.Join(home, ".agency.yaml"), nil
}

func Load(path string) (Config, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return Config{}, fmt.Errorf("resolve user home: %w", err)
	}
	configurationPath, err := expandConfigurationPath(path, home)
	if err != nil {
		return Config{}, err
	}
	content, err := os.ReadFile(configurationPath)
	if err != nil {
		return Config{}, fmt.Errorf("load configuration %s: %w", configurationPath, err)
	}

	var raw fileConfig
	decoder := yaml.NewDecoder(bytes.NewReader(content))
	decoder.KnownFields(true)
	if err := decoder.Decode(&raw); err != nil {
		return Config{}, fmt.Errorf("parse configuration %s: %w", configurationPath, err)
	}
	var extra any
	if err := decoder.Decode(&extra); !errors.Is(err, io.EOF) {
		if err == nil {
			return Config{}, fmt.Errorf("parse configuration %s: multiple YAML documents are not supported", configurationPath)
		}
		return Config{}, fmt.Errorf("parse configuration %s: %w", configurationPath, err)
	}

	instructions, err := resolveSources("instructions", raw.Instructions, home)
	if err != nil {
		return Config{}, err
	}
	skills, err := resolveSources("skills", raw.Skills, home)
	if err != nil {
		return Config{}, err
	}
	agents, err := resolveAgents(raw.Agents, home)
	if err != nil {
		return Config{}, err
	}
	return Config{
		InstructionSources: instructions,
		SkillSources:       skills,
		Agents:             agents,
	}, nil
}

func expandConfigurationPath(path, home string) (string, error) {
	if path == "" {
		return filepath.Join(home, ".agency.yaml"), nil
	}
	if path == "~" {
		return home, nil
	}
	if strings.HasPrefix(path, "~/") {
		return filepath.Join(home, strings.TrimPrefix(path, "~/")), nil
	}
	if filepath.IsAbs(path) {
		return filepath.Clean(path), nil
	}
	absolute, err := filepath.Abs(path)
	if err != nil {
		return "", fmt.Errorf("resolve configuration path %s: %w", path, err)
	}
	return absolute, nil
}

func resolveSources(section string, raw []sourceConfig, home string) ([]NamedPath, error) {
	sources := make([]NamedPath, 0, len(raw))
	names := make(map[string]struct{}, len(raw))
	for _, source := range raw {
		if !sourceNamePattern.MatchString(source.Name) {
			return nil, fmt.Errorf("%s: invalid source name %q", section, source.Name)
		}
		if _, found := names[source.Name]; found {
			return nil, fmt.Errorf("%s: duplicate source name %q", section, source.Name)
		}
		names[source.Name] = struct{}{}
		if source.Path == "" {
			return nil, fmt.Errorf("%s source %q: path is required", section, source.Name)
		}
		path := expandSourcePath(source.Path, home)
		metadata, err := os.Stat(path)
		if err != nil {
			return nil, fmt.Errorf("%s source directory %s: %w", section, path, err)
		}
		if !metadata.IsDir() {
			return nil, fmt.Errorf("%s source directory %s: not a directory", section, path)
		}
		for _, existing := range sources {
			if pathsOverlap(existing.Path, path) {
				return nil, fmt.Errorf("%s: overlapping source paths %s and %s", section, existing.Path, path)
			}
		}
		sources = append(sources, NamedPath{Name: source.Name, Path: path})
	}
	return sources, nil
}

func expandSourcePath(path, home string) string {
	if path == "~" {
		return home
	}
	if strings.HasPrefix(path, "~/") {
		return filepath.Clean(filepath.Join(home, strings.TrimPrefix(path, "~/")))
	}
	if filepath.IsAbs(path) {
		return filepath.Clean(path)
	}
	return filepath.Clean(filepath.Join(home, path))
}

func pathsOverlap(left, right string) bool {
	return pathContains(left, right) || pathContains(right, left)
}

func pathContains(parent, child string) bool {
	relative, err := filepath.Rel(parent, child)
	if err != nil {
		return false
	}
	return relative == "." || (relative != ".." && !strings.HasPrefix(relative, ".."+string(filepath.Separator)) && !filepath.IsAbs(relative))
}

func resolveAgents(raw []string, home string) ([]Agent, error) {
	if len(raw) == 0 {
		return nil, errors.New("agents must contain at least one supported agent")
	}
	agents := make([]Agent, 0, len(raw))
	seen := make(map[string]struct{}, len(raw))
	for _, id := range raw {
		definition, found := supportedAgents[id]
		if !found {
			return nil, fmt.Errorf("unsupported agent %q", id)
		}
		if _, found := seen[id]; found {
			return nil, fmt.Errorf("duplicate agent %q", id)
		}
		seen[id] = struct{}{}
		agents = append(agents, Agent{
			ID:              id,
			Name:            definition.name,
			SkillPath:       filepath.Join(home, filepath.FromSlash(definition.skillPath)),
			InstructionPath: filepath.Join(home, filepath.FromSlash(definition.instructionPath)),
		})
	}
	return agents, nil
}
