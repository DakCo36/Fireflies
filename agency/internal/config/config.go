package config

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
)

const homeEnvironment = "AGENCY_HOME"

type Options struct {
	Home                 string
	SkillSource          string
	UpstreamSkillSources []NamedPath
	NoUpstream           bool
	InstructionSource    string
	SkillTargets         []NamedPath
	Agents               []NamedPath
	CursorRulesTargets   []NamedPath
	IncludeCodexSystem   bool
	UseFrontmatterName   bool
}

type NamedPath struct {
	Name string
	Path string
}

type Config struct {
	SkillSource          string
	UpstreamSkillSources []NamedPath
	SkillTargets         []NamedPath
	InstructionSource    string
	Agents               []NamedPath
	CursorRulesTargets   []NamedPath
	UseFrontmatterName   bool
}

func ParseNamedPath(value string) (NamedPath, error) {
	name, path, found := strings.Cut(value, "=")
	if !found {
		return NamedPath{}, errors.New("target must use NAME=PATH format")
	}
	name = strings.TrimSpace(name)
	if name == "" {
		return NamedPath{}, errors.New("target name cannot be empty")
	}
	return NamedPath{Name: name, Path: path}, nil
}

func Resolve(options Options) (Config, error) {
	home := options.Home
	if home == "" {
		home = os.Getenv(homeEnvironment)
	}
	requiresHome := options.SkillSource == "" || options.InstructionSource == "" ||
		(!options.NoUpstream && len(options.UpstreamSkillSources) == 0)
	if home == "" && requiresHome {
		return Config{}, errors.New("--home or $AGENCY_HOME is required when source paths are not provided")
	}

	var err error
	if home != "" {
		home, err = ExpandPath(home)
		if err != nil {
			return Config{}, err
		}
	}
	skillSource := options.SkillSource
	if skillSource == "" {
		skillSource = appendPath(home, "Skills")
	} else if skillSource, err = ExpandPath(skillSource); err != nil {
		return Config{}, err
	}
	instructionSource := options.InstructionSource
	if instructionSource == "" {
		instructionSource = appendPath(home, "Instructions")
	} else if instructionSource, err = ExpandPath(instructionSource); err != nil {
		return Config{}, err
	}
	userHome, err := os.UserHomeDir()
	if err != nil {
		return Config{}, err
	}
	var upstreamSkillSources []NamedPath
	if options.NoUpstream {
		upstreamSkillSources = nil
	} else if len(options.UpstreamSkillSources) == 0 {
		upstreamSkillSources = []NamedPath{{
			Name: "matt-pocock",
			Path: appendPath(home, "Upstream", "matt-pocock-skills"),
		}}
	} else if upstreamSkillSources, err = expandNamedPaths(options.UpstreamSkillSources); err != nil {
		return Config{}, err
	}

	skillTargets := options.SkillTargets
	if len(skillTargets) == 0 {
		skillTargets = []NamedPath{
			{Name: "Claude", Path: filepath.Join(userHome, ".claude", "skills")},
			{Name: "Codex", Path: filepath.Join(userHome, ".codex", "skills")},
			{Name: "Gemini", Path: filepath.Join(userHome, ".gemini", "skills")},
			{Name: "Agent", Path: filepath.Join(userHome, ".agents", "skills")},
		}
	} else if skillTargets, err = expandNamedPaths(skillTargets); err != nil {
		return Config{}, err
	}
	if options.IncludeCodexSystem {
		skillTargets = append(skillTargets, NamedPath{
			Name: "Codex System",
			Path: filepath.Join(userHome, ".codex", "skills", ".system"),
		})
	}

	agents := options.Agents
	if len(agents) == 0 {
		agents = []NamedPath{
			{Name: "Claude", Path: filepath.Join(userHome, ".claude", "CLAUDE.md")},
			{Name: "Codex", Path: filepath.Join(userHome, ".codex", "AGENTS.md")},
			{Name: "Gemini", Path: filepath.Join(userHome, ".gemini", "GEMINI.md")},
			{Name: "OpenCode", Path: filepath.Join(userHome, ".config", "opencode", "AGENTS.md")},
			{Name: "Pi.dev", Path: filepath.Join(userHome, ".pi", "agent", "AGENTS.md")},
		}
	} else if agents, err = expandNamedPaths(agents); err != nil {
		return Config{}, err
	}
	cursorRulesTargets, err := expandNamedPaths(options.CursorRulesTargets)
	if err != nil {
		return Config{}, err
	}

	return Config{
		SkillSource:          skillSource,
		UpstreamSkillSources: upstreamSkillSources,
		SkillTargets:         skillTargets,
		InstructionSource:    instructionSource,
		Agents:               agents,
		CursorRulesTargets:   cursorRulesTargets,
		UseFrontmatterName:   options.UseFrontmatterName,
	}, nil
}

func expandNamedPaths(paths []NamedPath) ([]NamedPath, error) {
	expanded := make([]NamedPath, 0, len(paths))
	for _, namedPath := range paths {
		path, err := ExpandPath(namedPath.Path)
		if err != nil {
			return nil, err
		}
		expanded = append(expanded, NamedPath{Name: namedPath.Name, Path: path})
	}
	return expanded, nil
}

func ExpandPath(path string) (string, error) {
	if path == "~" || strings.HasPrefix(path, "~/") {
		userHome, err := os.UserHomeDir()
		if err != nil {
			return "", err
		}
		if path == "~" {
			return userHome, nil
		}
		return filepath.Join(userHome, strings.TrimPrefix(path, "~/")), nil
	}
	if filepath.IsAbs(path) {
		return path, nil
	}
	workingDirectory, err := os.Getwd()
	if err != nil {
		return "", err
	}
	if path == "" {
		return workingDirectory, nil
	}
	return workingDirectory + string(filepath.Separator) + path, nil
}

func appendPath(base string, elements ...string) string {
	path := base
	for _, element := range elements {
		if path == "" || strings.HasSuffix(path, string(filepath.Separator)) {
			path += element
		} else {
			path += string(filepath.Separator) + element
		}
	}
	return path
}
