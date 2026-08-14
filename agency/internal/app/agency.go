package app

import (
	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/report"
	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
)

type Agency struct {
	Config config.Config
	Agents agent.Collection
	Skills *skills.Manager
	Report report.Report
}

func Load(configuration config.Config) (*Agency, error) {
	agents, err := agent.Load(
		configuration.InstructionSource,
		configuration.Agents,
		configuration.CursorRulesTargets,
	)
	if err != nil {
		return nil, err
	}
	skillManager, err := skills.LoadManager(
		configuration.SkillSource,
		configuration.UpstreamSkillSources,
		configuration.SkillTargets,
		configuration.UseFrontmatterName,
	)
	if err != nil {
		return nil, err
	}
	builtReport, err := report.Build(skillManager.Source(), skillManager.Targets())
	if err != nil {
		return nil, err
	}
	return &Agency{
		Config: configuration,
		Agents: agents,
		Skills: skillManager,
		Report: builtReport,
	}, nil
}

func (agency *Agency) Reload() error {
	agents, err := agent.Load(
		agency.Config.InstructionSource,
		agency.Config.Agents,
		agency.Config.CursorRulesTargets,
	)
	if err != nil {
		return err
	}
	agency.Agents = agents
	if err := agency.Skills.Reload(); err != nil {
		return err
	}
	builtReport, err := report.Build(agency.Skills.Source(), agency.Skills.Targets())
	if err != nil {
		return err
	}
	agency.Report = builtReport
	return nil
}
