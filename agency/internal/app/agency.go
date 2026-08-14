package app

import (
	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
)

type Agency struct {
	Config config.Config
	Agents agent.Collection
	Skills *skills.Manager
}

func Load(configuration config.Config) (*Agency, error) {
	instructionTargets, skillTargets := targets(configuration.Agents)
	agents, err := agent.Load(configuration.InstructionSources, instructionTargets)
	if err != nil {
		return nil, err
	}
	skillManager, err := skills.LoadManager(configuration.SkillSources, skillTargets)
	if err != nil {
		return nil, err
	}
	return &Agency{Config: configuration, Agents: agents, Skills: skillManager}, nil
}

func (agency *Agency) Reload() error {
	instructionTargets, _ := targets(agency.Config.Agents)
	agents, err := agent.Load(agency.Config.InstructionSources, instructionTargets)
	if err != nil {
		return err
	}
	agency.Agents = agents
	return agency.Skills.Reload()
}

func targets(agents []config.Agent) ([]config.NamedPath, []config.NamedPath) {
	instructions := make([]config.NamedPath, 0, len(agents))
	skills := make([]config.NamedPath, 0, len(agents))
	for _, configured := range agents {
		instructions = append(instructions, config.NamedPath{Name: configured.Name, Path: configured.InstructionPath})
		skills = append(skills, config.NamedPath{Name: configured.Name, Path: configured.SkillPath})
	}
	return instructions, skills
}
